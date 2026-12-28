/- Target-neutral physical output-buffer publication over instruction event
   trees (`HaleTrace.Tree`).

   `ExecRec` extends `MeetsRW` with direct self-recursion: every `.load` must
   lie in `R`, every `.store` must lie in `Wset`, every `quiet` runtime call
   preserves `R` without exposing the stack frame, and every recursive
   `.call selfId` runs the same root tree from entry in any environment whose
   parameter registers carry the evaluated actuals.

   `LinkedWriter` packages verified physical byte-buffer execution and invalid
   span refusal for both 32-bit Wasm32 (`bits = 32, ptrBytes = 4`) and 64-bit
   native targets (`bits = 64, ptrBytes = 8`), connecting directly to
   `HaleIR.Structural.Output.publish` and `Written`. -/
namespace HaleTrace.Output
open HaleTrace

private local instance : Inhabited Term := ⟨.lit 0⟩

abbrev Heap := W → BitVec 8

def heap (m : HaleMemory.Bytes) : Heap := fun a => m a.toNat

def SpanSet (s : HaleMemory.Span) : W → Prop := fun a => s.contains a.toNat

def UnionSpan (a b : HaleMemory.Span) : W → Prop :=
  fun p => a.contains p.toNat ∨ b.contains p.toNat

def Heap.load (m : Heap) (a : W) (n : Nat) : W :=
  BitVec.ofNat 64 (HaleMemory.readLE (fun i => m (a + BitVec.ofNat 64 i)) 0 n)

def Heap.store (m : Heap) (a : W) (n : Nat) (v : W) : Heap :=
  fun p => if (p - a).toNat < n then HaleMemory.octets v.toNat (p - a).toNat else m p

def stepEnv (e : Env) (site : Nat) (x : W) : Env :=
  { e with oracle := fun s => if s = site then x else e.oracle s }

def Agree (A : W → Prop) (m₁ m₂ : Heap) : Prop := ∀ a, A a → m₁ a = m₂ a

def Covers (A : W → Prop) (a : W) (n : Nat) : Prop :=
  ∀ i < n, A (a + BitVec.ofNat 64 i)

theorem Agree.refl {A : W → Prop} (m : Heap) : Agree A m m := fun _ _ => rfl

theorem Agree.symm {A : W → Prop} {m₁ m₂ : Heap} (h : Agree A m₁ m₂) : Agree A m₂ m₁ :=
  fun a ha => (h a ha).symm

theorem Agree.trans {A : W → Prop} {m₁ m₂ m₃ : Heap}
    (h₁ : Agree A m₁ m₂) (h₂ : Agree A m₂ m₃) : Agree A m₁ m₃ :=
  fun a ha => (h₁ a ha).trans (h₂ a ha)

theorem Agree.load {A : W → Prop} {m₁ m₂ : Heap} {a : W} {n : Nat}
    (same : Agree A m₁ m₂) (cov : Covers A a n) :
    m₁.load a n = m₂.load a n := by
  unfold Heap.load
  apply congrArg (BitVec.ofNat 64)
  have haux : ∀ (k j : Nat), j + k ≤ n →
      HaleMemory.readLE (fun i => m₁ (a + BitVec.ofNat 64 i)) j k =
        HaleMemory.readLE (fun i => m₂ (a + BitVec.ofNat 64 i)) j k := by
    intro k
    induction k with
    | zero => intro _ _; rfl
    | succ k ih =>
      intro j hjk
      simp only [HaleMemory.readLE]
      rw [same _ (cov j (by omega)), ih (j + 1) (by omega)]
  exact haux n 0 (by omega)

theorem Agree.store {A : W → Prop} {m₁ m₂ : Heap} (same : Agree A m₁ m₂)
    (a : W) (n : Nat) (v : W) :
    Agree A (m₁.store a n v) (m₂.store a n v) := by
  intro p hp
  unfold Heap.store
  split
  · rfl
  · exact same p hp

def PlacedArgs (regs : List Nat) (vals : List W) (reg : Nat → W) : Prop :=
  regs.length = vals.length ∧
  ∀ i (hr : i < regs.length) (hv : i < vals.length), reg regs[i] = vals[i]

inductive ExecRec (R Wset : W → Prop) (selfId : Int) (quiet : List Int)
    (sp : Nat) (regs : List Nat) (root : Tree) :
    Tree → Env → Nat → (Nat → Nat) → Heap → (W → Heap → Prop) → Prop where
  | ret {v e site w m post} :
      post (v.eval sp w e) m →
      ExecRec R Wset selfId quiet sp regs root (.ret v) e site w m post
  | branchYes {c y n e site w m post} :
      c.holds sp w e = true →
      ExecRec R Wset selfId quiet sp regs root y e site w m post →
      ExecRec R Wset selfId quiet sp regs root (.branch c y n) e site w m post
  | branchNo {c y n e site w m post} :
      c.holds sp w e = false →
      ExecRec R Wset selfId quiet sp regs root n e site w m post →
      ExecRec R Wset selfId quiet sp regs root (.branch c y n) e site w m post
  | load {a k rest e site w m post} :
      Covers R (a.eval sp w e) k →
      ExecRec R Wset selfId quiet sp regs root rest
        (stepEnv e site (m.load (a.eval sp w e) k)) (site + 1)
        (fun s => if s = site then k else w s) m post →
      ExecRec R Wset selfId quiet sp regs root (.step (.load a k) rest) e site w m post
  | store {a k v rest e site w m post} :
      Covers Wset (a.eval sp w e) k →
      ExecRec R Wset selfId quiet sp regs root rest e (site + 1)
        (fun s => if s = site then 8 else w s)
        (m.store (a.eval sp w e) k (v.eval sp w e)) post →
      ExecRec R Wset selfId quiet sp regs root (.step (.store a k v) rest) e site w m post
  | quietCall {fn args rest e site w m post} :
      fn ∈ quiet → fn ≠ selfId →
      (∀ x m', Agree R m' m →
        ExecRec R Wset selfId quiet sp regs root rest (stepEnv e site x) (site + 1)
          (fun s => if s = site then 8 else w s) m' post) →
      ExecRec R Wset selfId quiet sp regs root (.step (.call fn args []) rest) e site w m post
  | selfCall {args rest e site w m post} {mid : W → Heap → Prop} :
      args.length = regs.length →
      (∀ eChild : Env, PlacedArgs regs (args.map (Term.eval sp w e)) eChild.reg →
        ExecRec R Wset selfId quiet sp regs root root eChild 0 (fun _ => 8) m mid) →
      (∀ retVal mMid, mid retVal mMid →
        ExecRec R Wset selfId quiet sp regs root rest (stepEnv e site retVal) (site + 1)
          (fun s => if s = site then 8 else w s) mMid post) →
      ExecRec R Wset selfId quiet sp regs root (.step (.call selfId args []) rest) e site w m post

theorem ExecRec.mono {R Wset : W → Prop} {selfId : Int} {quiet : List Int}
    {sp : Nat} {regs : List Nat} {root t : Tree} {e : Env} {site : Nat}
    {w : Nat → Nat} {m : Heap} {p q : W → Heap → Prop}
    (h : ∀ x last, p x last → q x last)
    (got : ExecRec R Wset selfId quiet sp regs root t e site w m p) :
    ExecRec R Wset selfId quiet sp regs root t e site w m q := by
  induction got with
  | ret hp => exact .ret (h _ _ hp)
  | branchYes hc _ ih => exact .branchYes hc (ih h)
  | branchNo hc _ ih => exact .branchNo hc (ih h)
  | load hcov _ ih => exact .load hcov (ih h)
  | store hcov _ ih => exact .store hcov (ih h)
  | quietCall hmem hne _ ih => exact .quietCall hmem hne (fun x m' same => ih x m' same h)
  | selfCall hlen hchild _ _ ihrest =>
    exact .selfCall hlen hchild (fun rv mm hm => ihrest rv mm hm h)

theorem ExecRec.widenW {R W₁ W₂ : W → Prop} {selfId : Int} {quiet : List Int}
    {sp : Nat} {regs : List Nat} {root t : Tree} {e : Env} {site : Nat}
    {w : Nat → Nat} {m : Heap} {post : W → Heap → Prop}
    (hsub : ∀ a, W₁ a → W₂ a)
    (got : ExecRec R W₁ selfId quiet sp regs root t e site w m post) :
    ExecRec R W₂ selfId quiet sp regs root t e site w m post := by
  induction got with
  | ret hp => exact .ret hp
  | branchYes hc _ ih => exact .branchYes hc ih
  | branchNo hc _ ih => exact .branchNo hc ih
  | load hcov _ ih => exact .load hcov ih
  | store hcov _ ih => exact .store (fun i hi => hsub _ (hcov i hi)) ih
  | quietCall hmem hne _ ih => exact .quietCall hmem hne (fun x m' same => ih x m' same)
  | selfCall hlen _ _ ihchild ihrest => exact .selfCall hlen ihchild ihrest

theorem ExecRec.congr {R Wset : W → Prop} {selfId : Int} {quiet : List Int}
    {sp : Nat} {regs : List Nat} {root t : Tree} {e : Env} {site : Nat}
    {w : Nat → Nat} {m₁ m₂ : Heap} {p : W → Heap → Prop}
    (same : Agree R m₁ m₂)
    (got : ExecRec R Wset selfId quiet sp regs root t e site w m₂ p) :
    ExecRec R Wset selfId quiet sp regs root t e site w m₁
      (fun x last₁ => ∃ last₂, Agree R last₁ last₂ ∧ p x last₂) := by
  induction got generalizing m₁ with
  | ret hp => exact .ret ⟨_, same, hp⟩
  | branchYes hc _ ih => exact .branchYes hc (ih same)
  | branchNo hc _ ih => exact .branchNo hc (ih same)
  | load hcov _ ih =>
    apply ExecRec.load hcov
    rw [same.load hcov]
    exact ih same
  | store hcov _ ih =>
    exact .store hcov (ih (same.store _ _ _))
  | quietCall hmem hne _ ih =>
    refine .quietCall hmem hne (fun x m₁' same' => ?_)
    exact ih x m₁' (same'.trans same) (Agree.refl m₁')
  | @selfCall args rest e site w m₂ post mid hlen _ _ ihchild ihrest =>
    refine .selfCall (mid := fun rv mm₁ => ∃ mm₂, Agree R mm₁ mm₂ ∧ mid rv mm₂)
      hlen (fun eChild hplaced => ihchild eChild hplaced same) ?_
    intro rv mm₁ ⟨mm₂, sameMid, hmid⟩
    exact ihrest rv mm₂ hmid sameMid

theorem ExecRec.frame {R₁ R₂ Wset : W → Prop} {selfId : Int} {quiet : List Int}
    {sp : Nat} {regs : List Nat} {root t : Tree} {e : Env} {site : Nat}
    {w : Nat → Nat} {m : Heap} {p : W → Heap → Prop}
    (hsub : ∀ a, R₁ a → R₂ a)
    (got : ExecRec R₁ Wset selfId quiet sp regs root t e site w m p) :
    ExecRec R₂ Wset selfId quiet sp regs root t e site w m
      (fun x last => p x last ∧ ∀ a, R₂ a → ¬ Wset a → last a = m a) := by
  induction got with
  | ret hp => exact .ret ⟨hp, fun _ _ _ => rfl⟩
  | branchYes hc _ ih => exact .branchYes hc ih
  | branchNo hc _ ih => exact .branchNo hc ih
  | load hcov _ ih => exact .load (fun i hi => hsub _ (hcov i hi)) ih
  | @store a k v rest e site w m₀ post hcov _ ih =>
    refine .store hcov (ih.mono ?_)
    intro x last ⟨hp, hkeep⟩
    refine ⟨hp, fun b hR2 hnotW => (hkeep b hR2 hnotW).trans ?_⟩
    unfold Heap.store
    split
    · rename_i hlt
      exfalso
      have hw := hcov (b - a.eval sp w e).toNat hlt
      rw [BitVec.ofNat_toNat, BitVec.setWidth_eq, BitVec.add_comm, BitVec.sub_add_cancel] at hw
      exact hnotW hw
    · rfl
  | @quietCall fn args rest e site w m₀ post hmem hne _ ih =>
    refine .quietCall hmem hne (fun x m' same₂ => ?_)
    have same₁ : Agree R₁ m' m₀ := fun b hb => same₂ b (hsub b hb)
    refine (ih x m' same₁).mono ?_
    intro y last ⟨hp, hkeep⟩
    exact ⟨hp, fun b hR2 hnotW => (hkeep b hR2 hnotW).trans (same₂ b hR2)⟩
  | @selfCall args rest e site w m₀ post mid hlen _ _ ihchild ihrest =>
    refine .selfCall (mid := fun rv mm => mid rv mm ∧ ∀ a, R₂ a → ¬ Wset a → mm a = m₀ a)
      hlen (fun eChild hplaced => ihchild eChild hplaced) ?_
    intro rv mm ⟨hmid, hkeep₁⟩
    refine (ihrest rv mm hmid).mono ?_
    intro y last ⟨hp, hkeep₂⟩
    exact ⟨hp, fun b hR2 hnotW => (hkeep₂ b hR2 hnotW).trans (hkeep₁ b hR2 hnotW)⟩

/-! ### Byte-memory & constructor-image layout lemmas -/

private theorem readLE_shift (m : HaleMemory.Bytes) (d : Nat) :
    ∀ (k j : Nat),
      HaleMemory.readLE (fun i => m (d + i)) j k = HaleMemory.readLE m (d + j) k
  | 0, _ => rfl
  | k + 1, j => by
    simp only [HaleMemory.readLE]
    rw [readLE_shift m d k (j + 1), show d + (j + 1) = d + j + 1 by omega]

theorem heap_load_at (m : HaleMemory.Bytes) {d k : Nat} (hfit : d + k ≤ 2^64) :
    (heap m).load (BitVec.ofNat 64 d) k = BitVec.ofNat 64 (HaleMemory.readLE m d k) := by
  unfold Heap.load heap
  apply congrArg (BitVec.ofNat 64)
  have hcong : ∀ (n j : Nat), j + n ≤ k →
      HaleMemory.readLE (fun i => m (BitVec.ofNat 64 d + BitVec.ofNat 64 i).toNat) j n =
        HaleMemory.readLE (fun i => m (d + i)) j n := by
    intro n
    induction n with
    | zero => intro _ _; rfl
    | succ n ih =>
      intro j hjn
      simp only [HaleMemory.readLE]
      have hd : (BitVec.ofNat 64 d).toNat = d := Nat.mod_eq_of_lt (by omega)
      have hj : (BitVec.ofNat 64 j).toNat = j := Nat.mod_eq_of_lt (by omega)
      have hsum : (BitVec.ofNat 64 d + BitVec.ofNat 64 j).toNat = d + j := by
        rw [BitVec.toNat_add, hd, hj, Nat.mod_eq_of_lt (by omega)]
      rw [hsum, ih (j + 1) (by omega)]
  rw [hcong k 0 (by omega), readLE_shift, Nat.add_zero]

theorem heap_store_one (m : HaleMemory.Bytes) {d : Nat} (hd : d < 2^64) (v : W) :
    (heap m).store (BitVec.ofNat 64 d) 1 v =
      heap (HaleMemory.replace m ⟨d, 1⟩ (fun _ => BitVec.ofNat 8 v.toNat)) := by
  funext p
  unfold Heap.store heap HaleMemory.replace
  have hd_nat : (BitVec.ofNat 64 d).toNat = d := Nat.mod_eq_of_lt hd
  by_cases hlt : (p - BitVec.ofNat 64 d).toNat < 1
  · have hzero : (p - BitVec.ofNat 64 d).toNat = 0 := by omega
    have hsub : p - BitVec.ofNat 64 d = 0#64 := BitVec.eq_of_toNat_eq hzero
    have hp_eq : p = BitVec.ofNat 64 d := by
      have := congrArg (· + BitVec.ofNat 64 d) hsub
      simpa [BitVec.sub_add_cancel] using this
    have hcont : (HaleMemory.Span.mk d 1).contains p.toNat := by
      rw [hp_eq, hd_nat]
      simp [HaleMemory.Span.contains, HaleMemory.Span.stop]
    rw [ite_eq_left hlt, hzero, ite_eq_left hcont]
    rfl
  · have hne : p.toNat ≠ d := by
      intro heq
      apply hlt
      have hp_eq : p = BitVec.ofNat 64 d := by
        apply BitVec.eq_of_toNat_eq
        rw [heq, hd_nat]
      rw [hp_eq, BitVec.sub_self]
      decide
    have hnot : ¬ (HaleMemory.Span.mk d 1).contains p.toNat := by
      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]
      omega
    rw [ite_eq_right hlt, ite_eq_right hnot]

theorem update_nil (m : HaleMemory.Bytes) (d : Nat) :
    HaleIR.Structural.Output.update m d [] = m := by
  funext q
  unfold HaleIR.Structural.Output.update HaleMemory.replace
  split
  · rename_i h
    simp only [HaleMemory.Span.contains, HaleMemory.Span.stop, List.length_nil] at h
    omega
  · rfl

theorem update_step (m : HaleMemory.Bytes) (d : Nat) (w : W) (ws : List W) :
    HaleIR.Structural.Output.update
      (HaleMemory.replace m ⟨d, 1⟩ (fun _ => BitVec.ofNat 8 w.toNat)) (d + 1) ws =
    HaleIR.Structural.Output.update m d (w :: ws) := by
  funext q
  unfold HaleIR.Structural.Output.update HaleMemory.replace
  split
  · rename_i htail
    simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at htail
    split
    · dsimp only
      have hidx : q - d = (q - (d + 1)) + 1 := by omega
      rw [hidx, List.getElem?_cons_succ]
    · rename_i hnot
      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop, List.length_cons] at hnot
      omega
  · rename_i htail
    simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at htail
    split
    · rename_i hhead
      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hhead
      have hq : q = d := by omega
      subst hq
      split
      · simp
      · rename_i hnot
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop, List.length_cons] at hnot
        omega
    · rename_i hhead
      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hhead
      split
      · rename_i hfull
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop, List.length_cons] at hfull
        omega
      · rfl

theorem covers_union_left {imgSpan dstSpan : HaleMemory.Span} {d k : Nat}
    (hins : (HaleMemory.Span.mk d k).inside imgSpan) (hbound : imgSpan.stop ≤ 2^64) :
    Covers (UnionSpan imgSpan dstSpan) (BitVec.ofNat 64 d) k := by
  intro i hi
  simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins hbound
  have hd : (BitVec.ofNat 64 d).toNat = d := Nat.mod_eq_of_lt (by omega)
  have hi' : (BitVec.ofNat 64 i).toNat = i := Nat.mod_eq_of_lt (by omega)
  have hsum : (BitVec.ofNat 64 d + BitVec.ofNat 64 i).toNat = d + i := by
    rw [BitVec.toNat_add, hd, hi', Nat.mod_eq_of_lt (by omega)]
  unfold UnionSpan
  left
  rw [hsum]
  simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]
  omega

theorem covers_span_one {s : HaleMemory.Span} {d : Nat}
    (hcont : s.contains d) (hbound : s.stop ≤ 2^64) :
    Covers (SpanSet s) (BitVec.ofNat 64 d) 1 := by
  intro i hi
  have hi0 : i = 0 := by omega
  subst hi0
  simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hcont hbound
  have hd : (BitVec.ofNat 64 d + BitVec.ofNat 64 0).toNat = d := by
    rw [show BitVec.ofNat 64 0 = 0#64 from rfl, BitVec.add_zero, BitVec.toNat_ofNat,
      Nat.mod_eq_of_lt (show d < 2^64 by omega)]
  unfold SpanSet
  rw [hd]
  exact hcont

inductive Image where
  | word (v : W)
  | ref (value : Image)
  | node (tag : Nat) (fields : List Image)
  deriving Repr

def FieldAt (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span) (p k v : Nat) : Prop :=
  (HaleMemory.Span.mk p k).inside imgSpan ∧ HaleMemory.readLE m p k = v

theorem FieldAt.low_byte {m : HaleMemory.Bytes} {imgSpan : HaleMemory.Span} {p v : Nat}
    (hf : FieldAt m imgSpan p 8 v) :
    FieldAt m imgSpan p 1 (v % 256) := by
  obtain ⟨hins, hread⟩ := hf
  refine ⟨?_, ?_⟩
  · simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins ⊢
    omega
  · simp only [HaleMemory.readLE, Nat.mul_zero, Nat.add_zero] at hread ⊢
    have hlt : (m p).toNat < 256 := (m p).isLt
    omega

theorem FieldAt.congr {m₁ m₂ : HaleMemory.Bytes} {imgSpan : HaleMemory.Span} {p k v : Nat}
    (same : ∀ q, imgSpan.contains q → m₁ q = m₂ q)
    (hf : FieldAt m₁ imgSpan p k v) : FieldAt m₂ imgSpan p k v := by
  obtain ⟨hins, hread⟩ := hf
  refine ⟨hins, ?_⟩
  rw [← hread]
  symm
  have hcong : ∀ n q, (HaleMemory.Span.mk q n).inside imgSpan →
      HaleMemory.readLE m₁ q n = HaleMemory.readLE m₂ q n := by
    intro n
    induction n with
    | zero => intro _ _; rfl
    | succ n ih =>
      intro q hq
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hq
      have hfirst : imgSpan.contains q := by
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]; omega
      have hnext : (HaleMemory.Span.mk (q + 1) n).inside imgSpan := by
        simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega
      simp only [HaleMemory.readLE, same q hfirst, ih (q + 1) hnext]
  exact hcong k p hins

inductive StoredImage (ptrBytes : Nat) (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span) :
    Nat → Image → Nat → Prop where
  | word {fuel v p} :
      FieldAt m imgSpan p 8 v.toNat →
      StoredImage ptrBytes m imgSpan fuel (.word v) p
  | ref {fuel x p q} :
      FieldAt m imgSpan p ptrBytes q →
      StoredImage ptrBytes m imgSpan fuel x q →
      StoredImage ptrBytes m imgSpan fuel (.ref x) p
  | node {fuel p q tag fields} :
      FieldAt m imgSpan p ptrBytes q →
      FieldAt m imgSpan q 4 tag →
      (∀ j child, fields[j]? = some child →
        StoredImage ptrBytes m imgSpan fuel child (q + 4 + 8 * j)) →
      StoredImage ptrBytes m imgSpan (fuel + 1) (.node tag fields) p

theorem StoredImage.congr {ptrBytes : Nat} {m₁ m₂ : HaleMemory.Bytes}
    {imgSpan : HaleMemory.Span} {fuel : Nat} {img : Image} {p : Nat}
    (same : ∀ q, imgSpan.contains q → m₁ q = m₂ q)
    (hs : StoredImage ptrBytes m₁ imgSpan fuel img p) :
    StoredImage ptrBytes m₂ imgSpan fuel img p := by
  induction hs with
  | word hf => exact .word (hf.congr same)
  | ref hp _ ih => exact .ref (hp.congr same) ih
  | node hp htag _ ih =>
    exact .node (hp.congr same) (htag.congr same) (fun j child hj => ih j child hj)

theorem StoredImage.ptr_lt {ptrBytes : Nat} (hptr : 0 < ptrBytes)
    {m : HaleMemory.Bytes} {imgSpan : HaleMemory.Span} {limit : Nat}
    (hlim : imgSpan.stop ≤ limit) {fuel : Nat} {img : Image} {p : Nat}
    (hs : StoredImage ptrBytes m imgSpan fuel img p) : p < limit := by
  simp only [HaleMemory.Span.stop] at hlim
  cases hs with
  | word hf =>
    have := hf.1
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this
    omega
  | ref hp _ =>
    have := hp.1
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this
    omega
  | node hp _ _ =>
    have := hp.1
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this
    omega

def byteFields (tailSlot : Nat) (w : W) (rest : Image) : List Image :=
  if tailSlot = 1 then [.word w, .ref rest] else [.ref rest, .word w]

structure StreamImage {A : Type} (v : HaleIR.Structural.Output.View A)
    (image : A → Image) (byteTag tailSlot : Nat) : Prop where
  tailOk : tailSlot ≤ 1
  tagOk : byteTag < 2^32
  classify : ∀ x : A,
    (v.words x = [] ∧ v.terminal x = x ∧
      ∃ t fs, t ≠ byteTag ∧ t < 2^32 ∧ image x = .node t fs) ∨
    (∃ w rest, v.words x = w :: v.words rest ∧ v.terminal x = v.terminal rest ∧
      v.span x = v.span rest + 1 ∧
      image x = .node byteTag (byteFields tailSlot w (image rest)))

theorem StoredImage.terminal {ptrBytes : Nat} {A : Type}
    {v : HaleIR.Structural.Output.View A} {image : A → Image} {byteTag tailSlot : Nat}
    (hstream : StreamImage v image byteTag tailSlot)
    {m : HaleMemory.Bytes} {imgSpan : HaleMemory.Span}
    {fuel : Nat} {x : A} {ptr : Nat}
    (hs : StoredImage ptrBytes m imgSpan fuel (image x) ptr) :
    ∃ tf tp, StoredImage ptrBytes m imgSpan tf (image (v.terminal x)) tp := by
  induction fuel generalizing x ptr with
  | zero =>
    rcases hstream.classify x with ⟨_, _, _, _, _, _, heq⟩ | ⟨_, _, _, _, _, heq⟩ <;>
      (rw [heq] at hs; cases hs)
  | succ fuel ih =>
    rcases hstream.classify x with ⟨_, hterm, _, _, _, _, _⟩ | ⟨w, rest, _, hterm, _, heq⟩
    · rw [hterm]; exact ⟨fuel + 1, ptr, hs⟩
    · rw [heq] at hs
      cases hs with
      | node _ _ hchildren =>
        have hchild : (byteFields tailSlot w (image rest))[tailSlot]? = some (.ref (image rest)) := by
          have h01 : tailSlot = 0 ∨ tailSlot = 1 := by have := hstream.tailOk; omega
          rcases h01 with h0 | h1
          · simp [byteFields, h0]
          · simp [byteFields, h1]
        have href := hchildren tailSlot (.ref (image rest)) hchild
        cases href with
        | ref _ hrest =>
          rw [hterm]
          exact ih hrest

/-! ### Target-neutral `LinkedWriter` interface & composition with `Output.Ready` -/

structure LinkedWriter (bits ptrBytes capacity : Nat)
    {A : Type} (v : HaleIR.Structural.Output.View A) (image : A → Image) where
  Ctx : Type
  limit : Nat
  limitBound : limit ≤ 2^bits
  capacityPos : 0 < capacity
  byteTag : Nat
  tailSlot : Nat
  stream : StreamImage v image byteTag tailSlot
  Ready : Ctx → Nat → Nat → W → W → Prop
  Exec : Ctx → (W → Prop) → (W → Prop) → Heap → (W → Heap → Prop) → Prop
  mono : ∀ {ctx R Wset m} {p q : W → Heap → Prop},
    (∀ x last, p x last → q x last) →
    Exec ctx R Wset m p → Exec ctx R Wset m q
  frame : ∀ {ctx R₁ R₂ Wset m} {p : W → Heap → Prop},
    (∀ a, R₁ a → R₂ a) →
    Exec ctx R₁ Wset m p →
    Exec ctx R₂ Wset m (fun x last => p x last ∧ ∀ a, R₂ a → ¬ Wset a → last a = m a)
  writeValid :
    ∀ (ctx : Ctx) (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span)
      (fuel outPtr dst : Nat) (off room : W) (x : A),
      Ready ctx outPtr dst off room →
      imgSpan.stop ≤ limit →
      dst + capacity ≤ limit →
      imgSpan.disjoint ⟨dst, capacity⟩ →
      StoredImage ptrBytes m imgSpan fuel (image x) outPtr →
      HaleIR.Structural.Output.Exact (v.words x) →
      off.toNat + room.toNat ≤ capacity →
      v.span x ≤ room.toNat →
      Exec ctx (UnionSpan imgSpan ⟨dst, capacity⟩)
        (SpanSet ⟨dst + off.toNat, v.span x⟩) (heap m)
        (fun ret last =>
          ret = BitVec.ofNat 64 (v.span x) ∧
          let after := HaleIR.Structural.Output.update m (dst + off.toNat) (v.words x)
          (∀ a, UnionSpan imgSpan ⟨dst, capacity⟩ a → last a = after a.toNat))
  refuseInvalid :
    ∀ (ctx : Ctx) (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span)
      (outPtr dst : Nat) (off room : W),
      Ready ctx outPtr dst off room →
      capacity < off.toNat + room.toNat →
      Exec ctx (UnionSpan imgSpan ⟨dst, capacity⟩) (fun _ => False) (heap m)
        (fun ret last =>
          ret = BitVec.ofInt 64 (-1) ∧
          ∀ a, UnionSpan imgSpan ⟨dst, capacity⟩ a → last a = m a.toNat)

structure Published {bits ptrBytes capacity : Nat} {A : Type}
    (v : HaleIR.Structural.Output.View A) (image : A → Image)
    (L : LinkedWriter bits ptrBytes capacity v image)
    (ctx : L.Ctx) (Keep : W → Prop) (m : HaleMemory.Bytes)
    (imgSpan : HaleMemory.Span) (fuel outPtr dst : Nat)
    (off room : W) (spec : A) : Prop where
  valid :
    HaleIR.Structural.Output.Fits bits ⟨dst, capacity⟩ off.toNat room.toNat →
    ∃ after,
      HaleIR.Structural.Output.publish v spec m bits ⟨dst, capacity⟩ off.toNat room.toNat =
        some (after, v.span spec, v.terminal spec) ∧
      HaleIR.Structural.Output.Written v spec m after bits ⟨dst, capacity⟩ off.toNat room.toNat ∧
      L.Exec ctx Keep (SpanSet ⟨dst + off.toNat, v.span spec⟩) (heap m)
        (fun ret last =>
          ret = BitVec.ofNat 64 (v.span spec) ∧
          v.span spec ≤ room.toNat ∧
          (∀ a, Keep a → last a = after a.toNat) ∧
          (∀ i (hi : i < (v.words spec).length),
            (last (BitVec.ofNat 64 (dst + off.toNat + i))).toNat = (v.words spec)[i].toNat) ∧
          (HaleIR.Structural.Output.readBack (fun p => last (BitVec.ofNat 64 p))
              (dst + off.toNat) (v.span spec)).foldr v.cons (v.terminal spec) = spec ∧
          (∀ a, Keep a →
            ¬ (HaleMemory.Span.mk (dst + off.toNat) (v.span spec)).contains a.toNat →
            last a = m a.toNat) ∧
          StoredImage ptrBytes (fun p => last (BitVec.ofNat 64 p)) imgSpan fuel (image spec) outPtr ∧
          ∃ tf tp,
            StoredImage ptrBytes (fun p => last (BitVec.ofNat 64 p))
              imgSpan tf (image (v.terminal spec)) tp)
  refused :
    capacity < off.toNat + room.toNat →
    HaleIR.Structural.Output.publish v spec m bits ⟨dst, capacity⟩ off.toNat room.toNat = none ∧
    L.Exec ctx Keep (fun _ => False) (heap m)
      (fun ret last =>
        ret = BitVec.ofInt 64 (-1) ∧
        ∀ a, Keep a → last a = m a.toNat)

theorem LinkedWriter.publish {bits ptrBytes capacity : Nat} {A : Type}
    {v : HaleIR.Structural.Output.View A} {image : A → Image}
    (L : LinkedWriter bits ptrBytes capacity v image)
    {Req : Type → Type} {body : HaleIR.Structural.Bodies Req} {req : Req A}
    {spec y : A} {off room : W}
    (hbits : bits ≤ 64)
    (hready : HaleIR.Structural.Output.Ready body req v spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (ctx : L.Ctx) (Keep : W → Prop) (m : HaleMemory.Bytes)
    (imgSpan : HaleMemory.Span) (fuel outPtr dst : Nat)
    (hctx : L.Ready ctx outPtr dst off room)
    (himg : imgSpan.stop ≤ L.limit)
    (hdst : dst + capacity ≤ L.limit)
    (hdisj : imgSpan.disjoint ⟨dst, capacity⟩)
    (hstored : StoredImage ptrBytes m imgSpan fuel (image spec) outPtr)
    (hkeep : ∀ a, UnionSpan imgSpan ⟨dst, capacity⟩ a → Keep a) :
    Published v image L ctx Keep m imgSpan fuel outPtr dst off room spec := by
  have hlim64 : L.limit ≤ 2^64 :=
    Nat.le_trans L.limitBound (Nat.pow_le_pow_right (by omega) hbits)
  constructor
  · intro hfit
    obtain ⟨after, hpub, hwritten⟩ := hready.write hcall m hfit
    rw [hsame] at hpub
    have hcap : off.toNat + room.toNat ≤ capacity := hfit.2.2.2
    have hbound : v.span spec ≤ room.toNat := hwritten.size
    have hexec := L.writeValid ctx m imgSpan fuel outPtr dst off room spec
      hctx himg hdst hdisj hstored hready.exact hcap hbound
    have hframed := L.frame hkeep hexec
    have hafter_eq : after = HaleIR.Structural.Output.update m (dst + off.toNat) (v.words spec) := by
      unfold HaleIR.Structural.Output.publish at hpub
      split at hpub
      · injection hpub with h1
        exact (congrArg Prod.fst h1).symm
      · contradiction
    refine ⟨after, hpub, hwritten, L.mono ?_ hframed⟩
    intro ret last ⟨⟨hret, hin⟩, hout⟩
    have hall : ∀ a, Keep a → last a = after a.toNat := by
      intro a ha
      by_cases hW : SpanSet ⟨dst + off.toNat, v.span spec⟩ a
      · have hU : UnionSpan imgSpan ⟨dst, capacity⟩ a := by
          right
          unfold SpanSet at hW
          simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hW ⊢
          omega
        rw [hin a hU, hafter_eq]
      · rw [hout a ha hW]
        symm
        exact hwritten.frame a.toNat (by simpa [SpanSet] using hW)
    have hbytes : ∀ i (hi : i < (v.words spec).length),
        (last (BitVec.ofNat 64 (dst + off.toNat + i))).toNat = (v.words spec)[i].toNat := by
      intro i hi
      have hlen : (v.words spec).length = v.span spec := v.length spec
      have hlt64 : dst + off.toNat + i < 2^64 := by omega
      have hU : UnionSpan imgSpan ⟨dst, capacity⟩ (BitVec.ofNat 64 (dst + off.toNat + i)) := by
        right
        rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hlt64]
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]
        omega
      rw [hall _ (hkeep _ hU), BitVec.toNat_ofNat, Nat.mod_eq_of_lt hlt64]
      have haddr := hwritten.addresses i (by omega)
      have hb := hwritten.bytes i hi
      simpa [haddr] using hb
    have hrec : (HaleIR.Structural.Output.readBack (fun p => last (BitVec.ofNat 64 p))
        (dst + off.toNat) (v.span spec)).foldr v.cons (v.terminal spec) = spec := by
      have hrsame : HaleIR.Structural.Output.readBack (fun p => last (BitVec.ofNat 64 p))
          (dst + off.toNat) (v.span spec) =
          HaleIR.Structural.Output.readBack after (dst + off.toNat) (v.span spec) := by
        unfold HaleIR.Structural.Output.readBack
        apply List.ext_getElem (by simp)
        intro i hi1 hi2
        simp only [List.getElem_ofFn]
        have hi : i < v.span spec := by simpa using hi1
        have hlt64 : dst + off.toNat + i < 2^64 := by omega
        have hU : UnionSpan imgSpan ⟨dst, capacity⟩ (BitVec.ofNat 64 (dst + off.toNat + i)) := by
          right
          rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hlt64]
          simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]
          omega
        rw [hall _ (hkeep _ hU), BitVec.toNat_ofNat, Nat.mod_eq_of_lt hlt64]
      rw [hrsame]
      exact hwritten.recover
    have hframe_out : ∀ a, Keep a →
        ¬ (HaleMemory.Span.mk (dst + off.toNat) (v.span spec)).contains a.toNat →
        last a = m a.toNat := by
      intro a ha hnot
      exact (hall a ha).trans (hwritten.frame a.toNat hnot)
    have hstored_last :
        StoredImage ptrBytes (fun p => last (BitVec.ofNat 64 p)) imgSpan fuel (image spec) outPtr := by
      refine hstored.congr ?_
      intro q hq
      have hq64 : q < 2^64 := by
        simp only [HaleMemory.Span.stop] at himg
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hq
        omega
      have hU : UnionSpan imgSpan ⟨dst, capacity⟩ (BitVec.ofNat 64 q) := by
        left; rwa [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq64]
      have hnotW : ¬ (HaleMemory.Span.mk (dst + off.toNat) (v.span spec)).contains q := by
        intro hcont
        simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hdisj
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hq hcont
        omega
      symm
      simpa [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq64] using
        hframe_out (BitVec.ofNat 64 q) (hkeep _ hU)
          (by simpa [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq64] using hnotW)
    exact ⟨hret, hbound, hall, hbytes, hrec, hframe_out, hstored_last,
      hstored_last.terminal L.stream⟩
  · intro hbad
    have hnone :
        HaleIR.Structural.Output.publish v spec m bits ⟨dst, capacity⟩ off.toNat room.toNat = none := by
      unfold HaleIR.Structural.Output.publish
      split
      · rename_i hok
        have := hok.1.2.2.2
        simp only at this
        omega
      · rfl
    have href := L.refuseInvalid ctx m imgSpan outPtr dst off room hctx hbad
    have hframed := L.frame hkeep href
    refine ⟨hnone, L.mono ?_ hframed⟩
    intro ret last ⟨⟨hret, _⟩, hout⟩
    exact ⟨hret, fun a ha => hout a ha id⟩

/-! ### Target-neutral symbolic frame analyzer (`WriterPlan` & `readWriterTree`) -/

inductive ScalarExpr where
  | off
  | room
  | lit (n : Nat)
  | add (a b : ScalarExpr)
  | sub (a b : ScalarExpr)
  | band (a b : ScalarExpr)
  | bor (a b : ScalarExpr)
  | bxor (a b : ScalarExpr)
  | shl (a : ScalarExpr) (n : Nat)
  | shr (a : ScalarExpr) (n : Nat)
  deriving DecidableEq, Repr

def ScalarExpr.eval (off room : W) : ScalarExpr → W
  | .off => off
  | .room => room
  | .lit n => BitVec.ofNat 64 n
  | .add a b => a.eval off room + b.eval off room
  | .sub a b => a.eval off room - b.eval off room
  | .band a b => a.eval off room &&& b.eval off room
  | .bor a b => a.eval off room ||| b.eval off room
  | .bxor a b => a.eval off room ^^^ b.eval off room
  | .shl a n => a.eval off room <<< n
  | .shr a n => a.eval off room >>> n

structure ScalarTest where
  bytes : Nat
  a : ScalarExpr
  b : ScalarExpr
  rel : Rel
  deriving DecidableEq, Repr

def ScalarTest.holds (off room : W) (c : ScalarTest) : Bool :=
  c.rel.test c.bytes (c.a.eval off room) (c.b.eval off room)

inductive WriterPlan where
  | refuse
  | stop
  | emit
  | fork (test : ScalarTest) (yes no : WriterPlan)
  | reject
  deriving DecidableEq, Repr

def WriterPlan.eval (off room : W) : WriterPlan → WriterPlan
  | .fork c y n => if c.holds off room then y.eval off room else n.eval off room
  | p => p

def ValidPlans (capacity : Nat) (planTerminal planByte : WriterPlan) : Prop :=
  ∀ off room : W,
    if off.toNat + room.toNat ≤ capacity then
      planTerminal.eval off room = .stop ∧
      planByte.eval off room = (if room == 0#64 then .stop else .emit)
    else
      planTerminal.eval off room = .refuse ∧
      planByte.eval off room = .refuse

structure WriterCfg where
  bits : Nat
  ptrBytes : Nat
  capacity : Nat
  selfId : Int
  createId : Int
  setId : Int
  releaseId : Int
  sp : Nat
  regs : List Nat
  xsSlot : Nat
  dstSlot : Nat
  offSlot : Nat
  roomSlot : Nat
  byteTag : Nat
  tailSlot : Nat
  deriving DecidableEq, Repr

def WriterCfg.quiet (c : WriterCfg) : List Int :=
  [c.createId, c.setId, c.releaseId]

def WriterCfg.valid (c : WriterCfg) : Bool :=
  ((c.bits == 32 && c.ptrBytes == 4) || (c.bits == 64 && c.ptrBytes == 8)) &&
  0 < c.capacity && c.capacity < 2^31 &&
  c.tailSlot ≤ 1 && c.byteTag < 2^32 &&
  c.regs.length == 5 && c.regs.Nodup && !c.regs.contains c.sp &&
  [c.xsSlot, c.dstSlot, c.offSlot, c.roomSlot].Nodup &&
  [c.xsSlot, c.dstSlot, c.offSlot, c.roomSlot].all (· < 4) &&
  c.selfId != c.createId && c.selfId != c.setId && c.selfId != c.releaseId &&
  c.createId != c.setId && c.createId != c.releaseId && c.setId != c.releaseId

private structure ValidCfg (c : WriterCfg) : Prop where
  bits_ptr : (c.bits = 32 ∧ c.ptrBytes = 4) ∨ (c.bits = 64 ∧ c.ptrBytes = 8)
  cap_pos : 0 < c.capacity
  cap_lt : c.capacity < 2^31
  tail_le : c.tailSlot ≤ 1
  tag_lt : c.byteTag < 2^32
  regs_len : c.regs.length = 5
  regs_nodup : c.regs.Nodup
  slots_nodup : [c.xsSlot, c.dstSlot, c.offSlot, c.roomSlot].Nodup
  slots_lt : ∀ sl ∈ [c.xsSlot, c.dstSlot, c.offSlot, c.roomSlot], sl < 4
  self_ne_create : c.selfId ≠ c.createId
  self_ne_set : c.selfId ≠ c.setId
  self_ne_release : c.selfId ≠ c.releaseId

private theorem WriterCfg.valid_props {c : WriterCfg} (hv : c.valid = true) : ValidCfg c := by
  simp only [WriterCfg.valid, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq,
    bne_iff_ne, decide_eq_true_eq, List.all_eq_true] at hv
  rcases hv with ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, h6⟩, h7⟩, _⟩, h8⟩, h9⟩, h10⟩, h11⟩, h12⟩, _⟩, _⟩, _⟩
  exact ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, h12⟩

private inductive Cell where
  | arena
  | scratch (site : Nat)
  | wrapper
  | payload
  | child
  | dst
  | tag
  | byteWord
  | selfRet
  | scalar (e : ScalarExpr)
  deriving DecidableEq, Repr

private structure Frame where
  args : List (Nat × Cell)
  sites : List (Option Cell) := []
  scopes : List (Nat × Bool) := []
  loaded : Bool := false
  stored : Bool := false
  recursed : Bool := false
  deriving DecidableEq, Repr

private def Frame.get (s : Frame) : Term → Option Cell
  | .arg r => s.args.lookup r
  | .read i | .result i => s.sites[i]?.join
  | .lit n => some (.scalar (.lit n))
  | _ => none

private def reifyScalar (s : Frame) : Term → Option ScalarExpr
  | .add a b => return .add (← reifyScalar s a) (← reifyScalar s b)
  | .sub a b => return .sub (← reifyScalar s a) (← reifyScalar s b)
  | .band a b => return .band (← reifyScalar s a) (← reifyScalar s b)
  | .bor a b => return .bor (← reifyScalar s a) (← reifyScalar s b)
  | .bxor a b => return .bxor (← reifyScalar s a) (← reifyScalar s b)
  | .shl a n => return .shl (← reifyScalar s a) n
  | .shr a n => return .shr (← reifyScalar s a) n
  | .plus a d => return .add (← reifyScalar s a) (.lit ((BitVec.ofInt 64 d).toNat))
  | t => do
    let .scalar e ← s.get t | none
    return e

private def isLow32Mask : Term → Bool
  | .lit n => n == 4294967295
  | _ => false

private def termLit : Term → Option Nat
  | .lit k => if k < 2^32 then some k else none
  | _ => none

private def stripLow32 : Term → Term
  | .band t m => if isLow32Mask m then stripLow32 t else .band t m
  | t => t

private def ptrAddr (bits : Nat) (s : Frame) (t : Term) : Option (Cell × Nat) :=
  if bits == 32 then
    match t with
    | .add (.band b m) dTerm => do
      guard (isLow32Mask m)
      let d ← termLit dTerm
      return (← s.get (stripLow32 b), d)
    | .band inner m => do
      guard (isLow32Mask m)
      match stripLow32 inner with
      | .add lhs rhs =>
        if let some d := termLit rhs then
          return (← s.get (stripLow32 lhs), d)
        else if let some d := termLit lhs then
          return (← s.get (stripLow32 rhs), d)
        else none
      | b => return (← s.get b, 0)
    | _ => none
  else
    match t with
    | .plus b d => do
      guard (0 ≤ d && d.toNat < 2^32)
      return (← s.get b, d.toNat)
    | .add b dTerm => do
      let d ← termLit dTerm
      return (← s.get b, d)
    | b => return (← s.get b, 0)

private def isDstAtOff (bits : Nat) (s : Frame) (t : Term) : Bool :=
  if bits == 32 then
    match t with
    | .band inner m =>
      isLow32Mask m &&
      match stripLow32 inner with
      | .add a b =>
        let ca := s.get (stripLow32 a)
        let cb := s.get (stripLow32 b)
        (ca == some .dst && reifyScalar s (stripLow32 b) == some .off) ||
        (cb == some .dst && reifyScalar s (stripLow32 a) == some .off)
      | _ => false
    | _ => false
  else
    match t with
    | .add a b =>
      (s.get a == some .dst && reifyScalar s b == some .off) ||
      (s.get b == some .dst && reifyScalar s a == some .off)
    | _ => false

private def isByteVal (s : Frame) : Term → Bool
  | .band t (.lit m) => m % 256 == 255 && isByteVal s t
  | t => s.get t == some .byteWord

private def ScalarExpr.isOff : ScalarExpr → Bool
  | .off => true
  | _ => false

private def ScalarExpr.isRoom : ScalarExpr → Bool
  | .room => true
  | _ => false

private def ScalarExpr.isLit (k : Nat) : ScalarExpr → Bool
  | .lit n => n == k
  | _ => false

private def isOffNext : ScalarExpr → Bool
  | .add a b => (a.isOff && b.isLit 1) || (a.isLit 1 && b.isOff)
  | _ => false

private def isRoomPrev : ScalarExpr → Bool
  | .sub a b => a.isRoom && b.isLit 1
  | .add a b =>
    (a.isRoom && b.isLit 18446744073709551615) ||
    (a.isLit 18446744073709551615 && b.isRoom)
  | _ => false

private def isOneLit : Term → Bool
  | .lit 1 => true
  | _ => false

private def isSelfPlusOne (s : Frame) : Term → Bool
  | .add a b =>
    (isOneLit b && s.get a == some .selfRet) ||
    (isOneLit a && s.get b == some .selfRet)
  | .plus a d => d == 1 && s.get a == some .selfRet
  | _ => false

private def stepFrame (cfg : WriterCfg) (isByte : Bool) (s : Frame) (ev : Event) :
    Option (Option Cell × Frame) := do
  match ev with
  | .load a k =>
    let (base, d) ← ptrAddr cfg.bits s a
    match base, d with
    | .wrapper, 0 =>
      guard (k == cfg.ptrBytes && !s.stored && !s.recursed)
      return (some .payload, { s with loaded := true })
    | .payload, 0 =>
      guard (k == 4 && !s.stored && !s.recursed)
      return (some .tag, { s with loaded := true })
    | .payload, off =>
      guard (isByte && !s.stored && !s.recursed)
      let childOff := 4 + 8 * cfg.tailSlot
      let wordOff := 4 + 8 * (1 - cfg.tailSlot)
      if off == childOff then
        guard (k == cfg.ptrBytes)
        return (some .child, { s with loaded := true })
      else if off == wordOff then
        guard (k == 8 || k == 1)
        return (some .byteWord, { s with loaded := true })
      else none
    | _, _ => none
  | .store a k v =>
    guard (isByte && !s.stored && !s.recursed && k == 1)
    guard (isDstAtOff cfg.bits s a && isByteVal s v)
    return (none, { s with stored := true })
  | .call fn args [] =>
    if fn == cfg.createId then
      let [a] := args | none
      guard (s.get a == some .arena && s.scopes.isEmpty && !s.loaded && !s.stored && !s.recursed)
      let site := s.sites.length
      return (some (.scratch site), { s with scopes := [(site, false)] })
    else if fn == cfg.setId then
      let [a] := args | none
      let [(site, false)] := s.scopes | none
      guard (s.get a == some .arena)
      return (none, { s with scopes := [(site, true)] })
    else if fn == cfg.releaseId then
      let [a] := args | none
      let [(site, true)] := s.scopes | none
      guard (s.get a == some (.scratch site))
      return (none, { s with scopes := [] })
    else if fn == cfg.selfId then
      guard (isByte && s.stored && !s.recursed && args.length == 5)
      guard (s.get args[0]! == some .arena)
      guard (s.get args[1 + cfg.xsSlot]! == some .child)
      guard (s.get args[1 + cfg.dstSlot]! == some .dst)
      let offNext ← reifyScalar s args[1 + cfg.offSlot]!
      let roomPrev ← reifyScalar s args[1 + cfg.roomSlot]!
      guard (isOffNext offNext && isRoomPrev roomPrev)
      return (some .selfRet, { s with recursed := true })
    else none
  | _ => none

private inductive BranchKind where
  | tagEq (k : Nat)
  | byteGt255
  | byteLt256
  | scalar (t : ScalarTest)

private def flippedByteArg (s : Frame) : Term → Option Term
  | .bxor x (.lit 9223372036854775808) => if isByteVal s x then some x else none
  | _ => none

private def matchTagEq (s : Frame) (t : Test) : Option Nat :=
  if t.rel == .eq && (t.bytes == 4 || t.bytes == 8) then
    if s.get t.a == some .tag then termLit t.b
    else if s.get t.b == some .tag then termLit t.a
    else none
  else none

private def classifyTest (s : Frame) (t : Test) : Option BranchKind :=
  if let some k := matchTagEq s t then some (.tagEq k)
  else if (flippedByteArg s t.b).isSome && t.bytes == 8 &&
      ((t.rel == .lt && t.a == .lit (255 ^^^ 9223372036854775808)) ||
       (t.rel == .le && t.a == .lit (256 ^^^ 9223372036854775808))) then
    some .byteGt255
  else if (flippedByteArg s t.a).isSome && t.bytes == 8 &&
      ((t.rel == .lt && t.b == .lit (256 ^^^ 9223372036854775808)) ||
       (t.rel == .le && t.b == .lit (255 ^^^ 9223372036854775808))) then
    some .byteLt256
  else do
    return .scalar ⟨t.bytes, ← reifyScalar s t.a, ← reifyScalar s t.b, t.rel⟩

private def followWriter (cfg : WriterCfg) (isByte : Bool) : Tree → Frame → WriterPlan
  | .ret v, s =>
    if !s.scopes.isEmpty then .reject
    else if !s.stored && !s.recursed then
      match reifyScalar s v with
      | some (.lit 0) => .stop
      | some (.lit 18446744073709551615) =>
        if !s.loaded then .refuse else .reject
      | _ => .reject
    else if isByte && s.stored && s.recursed && isSelfPlusOne s v then
      .emit
    else .reject
  | .step ev rest, s =>
    match stepFrame cfg isByte s ev with
    | none => .reject
    | some (cell, u) => followWriter cfg isByte rest { u with sites := u.sites ++ [cell] }
  | .branch c yes no, s =>
    match classifyTest s c with
    | none => .reject
    | some (.tagEq k) =>
      if isByte then
        if k == cfg.byteTag then followWriter cfg true yes s
        else followWriter cfg true no s
      else
        if k == cfg.byteTag then followWriter cfg false no s
        else
          let py := followWriter cfg false yes s
          let pn := followWriter cfg false no s
          if py == pn then py else .reject
    | some .byteGt255 =>
      if isByte then followWriter cfg true no s else .reject
    | some .byteLt256 =>
      if isByte then followWriter cfg true yes s else .reject
    | some (.scalar st) =>
      let py := followWriter cfg isByte yes s
      let pn := followWriter cfg isByte no s
      if py == .reject || pn == .reject then .reject
      else if py == pn then py
      else .fork st py pn
  | _, _ => .reject

private def initialFrame (cfg : WriterCfg) : Frame :=
  let pairs := [
    (cfg.regs[0]!, Cell.arena),
    (cfg.regs[1 + cfg.xsSlot]!, .wrapper),
    (cfg.regs[1 + cfg.dstSlot]!, .dst),
    (cfg.regs[1 + cfg.offSlot]!, .scalar .off),
    (cfg.regs[1 + cfg.roomSlot]!, .scalar .room)
  ]
  { args := pairs }

def readWriterTree (cfg : WriterCfg) (t : Tree) : Option (WriterPlan × WriterPlan) := do
  guard cfg.valid
  let f := initialFrame cfg
  let pt := followWriter cfg false t f
  let pb := followWriter cfg true t f
  guard (pt != .reject && pb != .reject)
  return (pt, pb)

/-! ### Soundness of `readWriterTree` -> `LinkedWriter` -/

def WriterReady (cfg : WriterCfg) (e : Env) (outPtr dst : Nat) (off room : W) : Prop :=
  e.reg cfg.regs[1 + cfg.xsSlot]! = BitVec.ofNat 64 outPtr ∧
  e.reg cfg.regs[1 + cfg.dstSlot]! = BitVec.ofNat 64 dst ∧
  e.reg cfg.regs[1 + cfg.offSlot]! = off ∧
  e.reg cfg.regs[1 + cfg.roomSlot]! = room

private inductive StepInv (cfg : WriterCfg) (isByte : Bool) (s : Frame) :
    Event → Option Cell → Frame → Prop where
  | loadWrapper {a} :
      ptrAddr cfg.bits s a = some (.wrapper, 0) →
      s.stored = false → s.recursed = false →
      StepInv cfg isByte s (.load a cfg.ptrBytes) (some .payload) { s with loaded := true }
  | loadTag {a} :
      ptrAddr cfg.bits s a = some (.payload, 0) →
      s.stored = false → s.recursed = false →
      StepInv cfg isByte s (.load a 4) (some .tag) { s with loaded := true }
  | loadChild {a} :
      isByte = true → s.stored = false → s.recursed = false →
      ptrAddr cfg.bits s a = some (.payload, 4 + 8 * cfg.tailSlot) →
      StepInv cfg isByte s (.load a cfg.ptrBytes) (some .child) { s with loaded := true }
  | loadWord {a k} :
      isByte = true → s.stored = false → s.recursed = false →
      ptrAddr cfg.bits s a = some (.payload, 4 + 8 * (1 - cfg.tailSlot)) →
      (k = 8 ∨ k = 1) →
      StepInv cfg isByte s (.load a k) (some .byteWord) { s with loaded := true }
  | storeByte {a v} :
      isByte = true → s.stored = false → s.recursed = false →
      isDstAtOff cfg.bits s a = true → isByteVal s v = true →
      StepInv cfg isByte s (.store a 1 v) none { s with stored := true }
  | callCreate {a} :
      s.get a = some .arena → s.scopes = [] →
      s.loaded = false → s.stored = false → s.recursed = false →
      StepInv cfg isByte s (.call cfg.createId [a] [])
        (some (.scratch s.sites.length)) { s with scopes := [(s.sites.length, false)] }
  | callSet {a site} :
      s.scopes = [(site, false)] → s.get a = some .arena →
      StepInv cfg isByte s (.call cfg.setId [a] []) none { s with scopes := [(site, true)] }
  | callRelease {a site} :
      s.scopes = [(site, true)] → s.get a = some (.scratch site) →
      StepInv cfg isByte s (.call cfg.releaseId [a] []) none { s with scopes := [] }
  | callSelf {args offNext roomPrev} :
      isByte = true → s.stored = true → s.recursed = false →
      args.length = 5 →
      s.get args[0]! = some .arena →
      s.get args[1 + cfg.xsSlot]! = some .child →
      s.get args[1 + cfg.dstSlot]! = some .dst →
      reifyScalar s args[1 + cfg.offSlot]! = some offNext →
      reifyScalar s args[1 + cfg.roomSlot]! = some roomPrev →
      isOffNext offNext = true → isRoomPrev roomPrev = true →
      StepInv cfg isByte s (.call cfg.selfId args []) (some .selfRet) { s with recursed := true }

private theorem stepFrame_inv {cfg : WriterCfg} {isByte : Bool} {s u : Frame}
    {ev : Event} {cell : Option Cell}
    (h : stepFrame cfg isByte s ev = some (cell, u)) :
    StepInv cfg isByte s ev cell u := by
  have bind_some : ∀ {α β : Type} {oa : Option α} {f : α → Option β} {b : β},
      oa.bind f = some b → ∃ x, oa = some x ∧ f x = some b := by
    intro α β oa f b hb
    cases oa with | none => cases hb | some x => exact ⟨x, rfl, hb⟩
  have guard_true : ∀ {b : Bool} {u0 : Unit},
      (@guard Option _ (b = true) _ = some u0) → b = true := by
    intro b u0 hg
    cases b with
    | true => rfl
    | false => cases hg
  unfold stepFrame at h
  simp only [Option.bind_eq_bind, Option.pure_def] at h
  cases ev with
  | load a k =>
    obtain ⟨⟨base, d⟩, hpa, h1⟩ := bind_some h
    cases base
    case wrapper =>
      cases d with
      | succ _ => cases h1
      | zero =>
        obtain ⟨_, hg, h2⟩ := bind_some h1
        obtain ⟨rfl, rfl⟩ := Option.some.inj h2
        have hg' := guard_true hg
        simp only [Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hg'
        rw [hg'.1.1]
        exact .loadWrapper hpa hg'.1.2 hg'.2
    case payload =>
      cases d with
      | zero =>
        obtain ⟨_, hg, h2⟩ := bind_some h1
        obtain ⟨rfl, rfl⟩ := Option.some.inj h2
        have hg' := guard_true hg
        simp only [Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hg'
        rw [hg'.1.1]
        exact .loadTag hpa hg'.1.2 hg'.2
      | succ d' =>
        obtain ⟨_, hg1, h2⟩ := bind_some h1
        have hg1' := guard_true hg1
        simp only [Bool.and_eq_true, Bool.not_eq_true'] at hg1'
        dsimp only at h2
        split at h2
        · rename_i hcoff
          have hdoff : d' + 1 = 4 + 8 * cfg.tailSlot := by simpa [beq_iff_eq] using hcoff
          obtain ⟨_, hg2, h3⟩ := bind_some h2
          obtain ⟨rfl, rfl⟩ := Option.some.inj h3
          have hk : k = cfg.ptrBytes := by simpa [beq_iff_eq] using guard_true hg2
          rw [hk]; rw [hdoff] at hpa
          exact .loadChild hg1'.1.1 hg1'.1.2 hg1'.2 hpa
        · split at h2
          · rename_i hwoff
            have hdoff : d' + 1 = 4 + 8 * (1 - cfg.tailSlot) := by simpa [beq_iff_eq] using hwoff
            obtain ⟨_, hg2, h3⟩ := bind_some h2
            obtain ⟨rfl, rfl⟩ := Option.some.inj h3
            have hk : k = 8 ∨ k = 1 := by
              simpa [Bool.or_eq_true, beq_iff_eq] using guard_true hg2
            rw [hdoff] at hpa
            exact .loadWord hg1'.1.1 hg1'.1.2 hg1'.2 hpa hk
          · cases h2
    all_goals cases h1
  | store a k v =>
    obtain ⟨_, hg1, h1⟩ := bind_some h
    obtain ⟨_, hg2, h2⟩ := bind_some h1
    obtain ⟨rfl, rfl⟩ := Option.some.inj h2
    have hg1' := guard_true hg1
    have hg2' := guard_true hg2
    simp only [Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq] at hg1' hg2'
    rw [hg1'.2]
    exact .storeByte hg1'.1.1.1 hg1'.1.1.2 hg1'.1.2 hg2'.1 hg2'.2
  | call fn args passed =>
    cases passed with
    | cons _ _ => cases h
    | nil =>
      dsimp only at h
      split at h
      · rename_i hfn
        have hfn' : fn = cfg.createId := by simpa [beq_iff_eq] using hfn
        subst hfn'
        cases args with | nil => cases h | cons a tl =>
        cases tl with | cons _ _ => cases h | nil =>
        dsimp only at h
        obtain ⟨_, hg, h1⟩ := bind_some h
        obtain ⟨rfl, rfl⟩ := Option.some.inj h1
        have hg' := guard_true hg
        simp only [Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true', List.isEmpty_iff] at hg'
        exact .callCreate hg'.1.1.1.1 hg'.1.1.1.2 hg'.1.1.2 hg'.1.2 hg'.2
      · split at h
        · rename_i hfn
          have hfn' : fn = cfg.setId := by simpa [beq_iff_eq] using hfn
          subst hfn'
          cases args with | nil => cases h | cons a tl =>
          cases tl with | cons _ _ => cases h | nil =>
          cases hsc : s.scopes with | nil => simp [hsc] at h | cons hd tl2 =>
          cases tl2 with | cons _ _ => simp [hsc] at h | nil =>
          rcases hd with ⟨sc, act⟩
          cases act with
          | true => simp [hsc] at h
          | false =>
            rw [hsc] at h
            dsimp only at h
            obtain ⟨_, hg, h1⟩ := bind_some h
            obtain ⟨rfl, rfl⟩ := Option.some.inj h1
            have hg' : s.get a = some .arena := by simpa [beq_iff_eq] using guard_true hg
            exact .callSet hsc hg'
        · split at h
          · rename_i hfn
            have hfn' : fn = cfg.releaseId := by simpa [beq_iff_eq] using hfn
            subst hfn'
            cases args with | nil => cases h | cons a tl =>
            cases tl with | cons _ _ => cases h | nil =>
            cases hsc : s.scopes with | nil => simp [hsc] at h | cons hd tl2 =>
            cases tl2 with | cons _ _ => simp [hsc] at h | nil =>
            rcases hd with ⟨sc, act⟩
            cases act with
            | false => simp [hsc] at h
            | true =>
              rw [hsc] at h
              dsimp only at h
              obtain ⟨_, hg, h1⟩ := bind_some h
              obtain ⟨rfl, rfl⟩ := Option.some.inj h1
              have hg' : s.get a = some (.scratch sc) := by simpa [beq_iff_eq] using guard_true hg
              exact .callRelease hsc hg'
          · split at h
            · rename_i hfn
              have hfn' : fn = cfg.selfId := by simpa [beq_iff_eq] using hfn
              subst hfn'
              obtain ⟨_, hg1, h1⟩ := bind_some h
              obtain ⟨_, hg2, h2⟩ := bind_some h1
              obtain ⟨_, hg3, h3⟩ := bind_some h2
              obtain ⟨_, hg4, h4⟩ := bind_some h3
              obtain ⟨offNext, hoffN, h5⟩ := bind_some h4
              obtain ⟨roomPrev, hroomP, h6⟩ := bind_some h5
              obtain ⟨_, hg5, h7⟩ := bind_some h6
              obtain ⟨rfl, rfl⟩ := Option.some.inj h7
              have hg1' := guard_true hg1
              have hg2' : s.get args[0]! = some .arena := by simpa [beq_iff_eq] using guard_true hg2
              have hg3' : s.get args[1 + cfg.xsSlot]! = some .child := by
                simpa [beq_iff_eq] using guard_true hg3
              have hg4' : s.get args[1 + cfg.dstSlot]! = some .dst := by
                simpa [beq_iff_eq] using guard_true hg4
              have hg5' := guard_true hg5
              simp only [Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq] at hg1' hg5'
              exact .callSelf hg1'.1.1.1 hg1'.1.1.2 hg1'.1.2 hg1'.2
                hg2' hg3' hg4' hoffN hroomP hg5'.1 hg5'.2
            · cases h

private theorem stepFrame_mono_flags {cfg : WriterCfg} {isByte : Bool} {s u : Frame}
    {ev : Event} {cell : Option Cell}
    (h : stepFrame cfg isByte s ev = some (cell, u)) :
    (s.loaded = true → u.loaded = true) ∧
    (s.stored = true → u.stored = true) ∧
    (s.recursed = true → u.recursed = true) := by
  cases stepFrame_inv h with
  | loadWrapper _ _ _ | loadTag _ _ _ | loadChild _ _ _ _ | loadWord _ _ _ _ _ =>
    exact ⟨fun _ => rfl, id, id⟩
  | storeByte _ _ _ _ _ => exact ⟨id, fun _ => rfl, id⟩
  | callCreate _ _ _ _ _ | callSet _ _ | callRelease _ _ => exact ⟨id, id, id⟩
  | callSelf _ _ _ _ _ _ _ _ _ _ _ => exact ⟨id, id, fun _ => rfl⟩

private theorem not_refuse_of_flags (cfg : WriterCfg) (isByte : Bool)
    (off room : W) (t : Tree) :
    ∀ (s : Frame), (s.loaded = true ∨ s.stored = true ∨ s.recursed = true) →
      (followWriter cfg isByte t s).eval off room ≠ .refuse := by
  induction t generalizing isByte with
  | halt | stuck _ => intro s _ h; cases h
  | ret v =>
    intro s hfl
    unfold followWriter
    split
    · intro h; cases h
    · split
      · rename_i hnsr
        simp only [Bool.and_eq_true, Bool.not_eq_true'] at hnsr
        have hl : s.loaded = true := by
          rcases hfl with hl | hs | hr
          · exact hl
          · rw [hnsr.1] at hs; cases hs
          · rw [hnsr.2] at hr; cases hr
        rw [hl]
        cases reifyScalar s v with
        | none => intro h; cases h
        | some se =>
          cases se with
          | lit n =>
            split
            · intro h; cases h
            · intro h; cases h
            · intro h; cases h
          | _ => intro h; cases h
      · split <;> (intro h; cases h)
  | step ev rest ih =>
    intro s hfl
    unfold followWriter
    cases hstep : stepFrame cfg isByte s ev with
    | none => intro h; cases h
    | some pair =>
      rcases pair with ⟨cell, u⟩
      have hmono := stepFrame_mono_flags hstep
      have hfl' : u.loaded = true ∨ u.stored = true ∨ u.recursed = true := by
        rcases hfl with hl | hs | hr
        · exact Or.inl (hmono.1 hl)
        · exact Or.inr (Or.inl (hmono.2.1 hs))
        · exact Or.inr (Or.inr (hmono.2.2 hr))
      exact ih isByte { u with sites := u.sites ++ [cell] } hfl'
  | branch c yes no ihy ihn =>
    intro s hfl
    cases isByte with
    | true =>
      unfold followWriter
      cases classifyTest s c with
      | none => intro h; cases h
      | some bk =>
        cases bk with
        | tagEq k =>
          simp only [ite_true]
          split
          · exact ihy true s hfl
          · exact ihn true s hfl
        | byteGt255 =>
          simp only [ite_true]
          exact ihn true s hfl
        | byteLt256 =>
          simp only [ite_true]
          exact ihy true s hfl
        | scalar st =>
          have hy := ihy true s hfl
          have hn := ihn true s hfl
          dsimp only
          split
          · intro h; cases h
          · split
            · exact hy
            · simp only [WriterPlan.eval]; split <;> assumption
    | false =>
      unfold followWriter
      cases classifyTest s c with
      | none => intro h; cases h
      | some bk =>
        cases bk with
        | tagEq k =>
          simp only [Bool.false_eq_true, ite_false]
          split
          · exact ihn false s hfl
          · split
            · exact ihy false s hfl
            · intro h; cases h
        | byteGt255 =>
          simp only [Bool.false_eq_true, ite_false]
          intro h; cases h
        | byteLt256 =>
          simp only [Bool.false_eq_true, ite_false]
          intro h; cases h
        | scalar st =>
          have hy := ihy false s hfl
          have hn := ihn false s hfl
          dsimp only
          split
          · intro h; cases h
          · split
            · exact hy
            · simp only [WriterPlan.eval]; split <;> assumption

private structure LiveVals where
  arena : W
  xs : Nat
  dst : Nat
  off : W
  room : W
  payload : Option Nat := none
  child : Option Nat := none
  tag : Option Nat := none
  word : Option W := none
  selfRet : Option W := none

private def CellHolds (limit : Nat) (_ : Nat) (_ : Nat → Nat) (e : Env)
    (lv : LiveVals) (site : Nat) (v : W) : Cell → Prop
  | .arena => v = lv.arena
  | .scratch k => k < site ∧ v = e.oracle k
  | .wrapper => v = BitVec.ofNat 64 lv.xs
  | .dst => v = BitVec.ofNat 64 lv.dst
  | .payload => ∃ q, lv.payload = some q ∧ q < limit ∧ v = BitVec.ofNat 64 q
  | .child => ∃ cp, lv.child = some cp ∧ cp < limit ∧ v = BitVec.ofNat 64 cp
  | .tag => ∃ tg, lv.tag = some tg ∧ tg < 2^32 ∧ v = BitVec.ofNat 64 tg
  | .byteWord => ∃ bw, lv.word = some bw ∧ v &&& 255#64 = bw &&& 255#64 ∧
      (v = bw ∨ v = BitVec.ofNat 64 (bw.toNat % 256))
  | .selfRet => ∃ rv, lv.selfRet = some rv ∧ v = rv
  | .scalar se => v = se.eval lv.off lv.room

private def FrameHolds (limit : Nat) (sp : Nat) (w : Nat → Nat) (e : Env)
    (lv : LiveVals) (s : Frame) : Prop :=
  (∀ r c, s.args.lookup r = some c → CellHolds limit sp w e lv s.sites.length (e.reg r) c) ∧
  (∀ i c, s.sites[i]? = some (some c) →
    CellHolds limit sp w e lv s.sites.length (e.oracle i &&& mask (w i)) c ∧
    CellHolds limit sp w e lv s.sites.length (e.oracle i) c) ∧
  (s.loaded = false → lv.payload = none ∧ lv.child = none ∧ lv.tag = none ∧ lv.word = none)

private theorem Frame.get_sound {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame} (hf : FrameHolds limit sp w e lv s)
    {t : Term} {c : Cell} (hg : s.get t = some c) :
    CellHolds limit sp w e lv s.sites.length (t.eval sp w e) c := by
  cases t <;> simp only [Frame.get] at hg
  case arg r => exact hf.1 r c hg
  case lit n =>
    injection hg with hc; subst hc
    rfl
  case read i =>
    have hi : s.sites[i]? = some (some c) := by
      cases hs : s.sites[i]? <;> simp_all
    exact (hf.2.1 i c hi).1
  case result i =>
    have hi : s.sites[i]? = some (some c) := by
      cases hs : s.sites[i]? <;> simp_all
    exact (hf.2.1 i c hi).2
  all_goals cases hg

private theorem reifyScalar_sound {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame} (hf : FrameHolds limit sp w e lv s) :
    ∀ {t : Term} {se : ScalarExpr},
      reifyScalar s t = some se →
      t.eval sp w e = se.eval lv.off lv.room := by
  intro t
  induction t with
  | add a b iha ihb =>
    intro se h; simp only [reifyScalar, Option.bind_eq_bind] at h
    cases ha : reifyScalar s a <;> simp [ha] at h
    cases hb : reifyScalar s b <;> simp [hb] at h
    subst h; simp [Term.eval, ScalarExpr.eval, iha ha, ihb hb]
  | sub a b iha ihb =>
    intro se h; simp only [reifyScalar, Option.bind_eq_bind] at h
    cases ha : reifyScalar s a <;> simp [ha] at h
    cases hb : reifyScalar s b <;> simp [hb] at h
    subst h; simp [Term.eval, ScalarExpr.eval, iha ha, ihb hb]
  | band a b iha ihb =>
    intro se h; simp only [reifyScalar, Option.bind_eq_bind] at h
    cases ha : reifyScalar s a <;> simp [ha] at h
    cases hb : reifyScalar s b <;> simp [hb] at h
    subst h; simp [Term.eval, ScalarExpr.eval, iha ha, ihb hb]
  | bor a b iha ihb =>
    intro se h; simp only [reifyScalar, Option.bind_eq_bind] at h
    cases ha : reifyScalar s a <;> simp [ha] at h
    cases hb : reifyScalar s b <;> simp [hb] at h
    subst h; simp [Term.eval, ScalarExpr.eval, iha ha, ihb hb]
  | bxor a b iha ihb =>
    intro se h; simp only [reifyScalar, Option.bind_eq_bind] at h
    cases ha : reifyScalar s a <;> simp [ha] at h
    cases hb : reifyScalar s b <;> simp [hb] at h
    subst h; simp [Term.eval, ScalarExpr.eval, iha ha, ihb hb]
  | shl a n iha =>
    intro se h; simp only [reifyScalar, Option.bind_eq_bind] at h
    cases ha : reifyScalar s a <;> simp [ha] at h
    subst h; simp [Term.eval, ScalarExpr.eval, iha ha]
  | shr a n iha =>
    intro se h; simp only [reifyScalar, Option.bind_eq_bind] at h
    cases ha : reifyScalar s a <;> simp [ha] at h
    subst h; simp [Term.eval, ScalarExpr.eval, iha ha]
  | plus a d iha =>
    intro se h
    unfold reifyScalar at h
    cases ha : reifyScalar s a with
    | none => simp [ha] at h
    | some inner =>
      rw [ha] at h
      simp only [Option.pure_def, Option.bind_eq_bind, Option.bind] at h
      injection h with hse; subst hse
      dsimp only [Term.eval, ScalarExpr.eval]
      rw [iha ha, BitVec.ofNat_toNat, BitVec.setWidth_eq]
  | lit n =>
    intro se h
    unfold reifyScalar Frame.get at h
    simp only [Option.pure_def, Option.bind_eq_bind, Option.bind] at h
    injection h with hse; subst hse; rfl
  | arg r =>
    intro se h
    unfold reifyScalar at h
    cases hg : s.get (.arg r) with
    | none => simp [hg] at h
    | some cell =>
      rw [hg] at h
      cases cell <;> simp at h
      subst h
      exact Frame.get_sound hf hg
  | read r =>
    intro se h
    unfold reifyScalar at h
    cases hg : s.get (.read r) with
    | none => simp [hg] at h
    | some cell =>
      rw [hg] at h
      cases cell <;> simp at h
      subst h
      exact Frame.get_sound hf hg
  | result r =>
    intro se h
    unfold reifyScalar at h
    cases hg : s.get (.result r) with
    | none => simp [hg] at h
    | some cell =>
      rw [hg] at h
      cases cell <;> simp at h
      subst h
      exact Frame.get_sound hf hg
  | frame _ | image _ | fresh _ | mul _ _ | pick _ _ _ _ _ _ =>
    intro se h
    unfold reifyScalar Frame.get at h
    cases h

private theorem stripLow32_eq {sp : Nat} {w : Nat → Nat} {e : Env} :
    ∀ (t : Term), ((stripLow32 t).eval sp w e).toNat < 2^32 →
      t.eval sp w e = (stripLow32 t).eval sp w e := by
  intro t
  induction t with
  | band a b iha _ =>
    cases hb : isLow32Mask b with
    | false =>
      intro _
      simp [stripLow32, hb]
    | true =>
      have hbm : b = .lit 4294967295 := by
        cases b <;> simp [isLow32Mask] at hb
        exact congrArg Term.lit hb
      subst hbm
      intro hlt
      have hst : stripLow32 (.band a (.lit 4294967295)) = stripLow32 a := by
        rfl
      rw [hst] at hlt ⊢
      have heq := iha hlt
      simp only [Term.eval]
      rw [heq]
      apply BitVec.eq_of_toNat_eq
      simp only [BitVec.toNat_and, BitVec.toNat_ofNat]
      rw [show 4294967295 % 2^64 = 2^32 - 1 by decide,
        Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt hlt]
  | _ => intro _; rfl

private theorem isByteVal_sound {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame} (hf : FrameHolds limit sp w e lv s) :
    ∀ {v : Term}, isByteVal s v = true →
      ∃ bw, lv.word = some bw ∧
        (v.eval sp w e) &&& 255#64 = bw &&& 255#64 ∧
        (bw.toNat < 256 → v.eval sp w e = bw) := by
  intro v
  induction v with
  | band a b iha ihb =>
    clear ihb
    intro h
    cases b <;> simp [isByteVal, Frame.get] at h
    rename_i m
    obtain ⟨hm, ha⟩ := h
    obtain ⟨bw, hbw, hlow, hsmall⟩ := iha ha
    have hdvd : 256 ∣ 2^64 := by decide
    have hm8 : (m % 2^64) % 256 = 255 := by
      rw [Nat.mod_mod_of_dvd _ hdvd]; exact hm
    refine ⟨bw, hbw, ?_, ?_⟩
    · apply BitVec.eq_of_toNat_eq
      have h1 := congrArg BitVec.toNat hlow
      simp only [Term.eval, BitVec.toNat_and, BitVec.toNat_ofNat] at h1 ⊢
      rw [show 255 % 2^64 = 2^8 - 1 by decide] at h1 ⊢
      rw [Nat.and_two_pow_sub_one_eq_mod, Nat.and_two_pow_sub_one_eq_mod] at h1
      rw [Nat.and_two_pow_sub_one_eq_mod, Nat.and_two_pow_sub_one_eq_mod,
        Nat.and_mod_two_pow, show 2^8 = 256 by decide, hm8,
        show 255 = 2^8 - 1 by decide, Nat.and_two_pow_sub_one_eq_mod,
        Nat.mod_mod, h1]
    · intro hlt
      simp only [Term.eval]
      rw [hsmall hlt]
      apply BitVec.eq_of_toNat_eq
      simp only [BitVec.toNat_and, BitVec.toNat_ofNat]
      have hmod := @Nat.and_mod_two_pow bw.toNat (m % 2^64) 8
      rw [show 2^8 = 256 by decide, Nat.mod_eq_of_lt hlt, hm8,
        show 255 = 2^8 - 1 by decide, Nat.and_two_pow_sub_one_eq_mod,
        Nat.mod_eq_of_lt hlt] at hmod
      have hle : bw.toNat &&& (m % 2^64) < 256 := Nat.lt_of_le_of_lt Nat.and_le_left hlt
      rwa [Nat.mod_eq_of_lt hle] at hmod
  | _ =>
    intro h
    simp only [isByteVal, beq_iff_eq] at h
    obtain ⟨bw, hbw, hlow, hor⟩ := Frame.get_sound hf h
    refine ⟨bw, hbw, hlow, ?_⟩
    intro hlt
    rcases hor with heq | hmod
    · exact heq
    · rw [hmod, Nat.mod_eq_of_lt hlt, BitVec.ofNat_toNat, BitVec.setWidth_eq]

private theorem matchTagEq_sound {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame} (hf : FrameHolds limit sp w e lv s)
    {t : Test} {k : Nat} (hm : matchTagEq s t = some k) :
    k < 2^32 ∧ ∃ tg, lv.tag = some tg ∧ tg < 2^32 ∧
      t.holds sp w e = decide (tg = k) := by
  unfold matchTagEq at hm
  split at hm <;> try simp at hm
  rename_i hrel
  simp only [Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq] at hrel
  obtain ⟨hr, hb48⟩ := hrel
  have checkPair : ∀ {u : Term} (hu : s.get u = some .tag) (hk : k < 2^32)
      (ht : (t.a = u ∧ t.b = .lit k) ∨ (t.a = .lit k ∧ t.b = u)),
      k < 2^32 ∧ ∃ tg, lv.tag = some tg ∧ tg < 2^32 ∧ t.holds sp w e = decide (tg = k) := by
    intro u hu hk ht
    obtain ⟨tg, htg, htg_lt, hu_ev⟩ := Frame.get_sound hf hu
    refine ⟨hk, tg, htg, htg_lt, ?_⟩
    unfold Test.holds Rel.test
    rw [hr]
    have hmask : ∀ z < 2^32, BitVec.ofNat 64 z &&& mask t.bytes = BitVec.ofNat 64 z := by
      intro z hz
      apply BitVec.eq_of_toNat_eq
      rcases hb48 with h4 | h8
      · rw [h4, show mask 4 = BitVec.ofNat 64 (2^32 - 1) by decide]
        simp only [BitVec.toNat_and, BitVec.toNat_ofNat]
        rw [Nat.mod_eq_of_lt (show z < 2^64 by omega),
          show (2^32 - 1) % 2^64 = 2^32 - 1 by decide,
          Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt hz]
      · rw [h8, show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]
    rcases ht with ⟨ha, hb⟩ | ⟨ha, hb⟩
    · rw [ha, hb, hu_ev]; simp only [Term.eval]
      rw [hmask tg htg_lt, hmask k hk]
      by_cases heq : tg = k
      · subst heq; simp
      · simp only [heq, decide_false, beq_eq_false_iff_ne]
        intro hbv
        have := congrArg BitVec.toNat hbv
        simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt (show tg < 2^64 by omega),
          Nat.mod_eq_of_lt (show k < 2^64 by omega)] at this
        exact heq this
    · rw [ha, hb, hu_ev]; simp only [Term.eval]
      rw [hmask tg htg_lt, hmask k hk]
      by_cases heq : tg = k
      · subst heq; simp
      · simp only [heq, decide_false, beq_eq_false_iff_ne]
        intro hbv
        have := congrArg BitVec.toNat hbv
        simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt (show tg < 2^64 by omega),
          Nat.mod_eq_of_lt (show k < 2^64 by omega)] at this
        exact heq this.symm
  split at hm
  · rename_i hga
    have htag_a : s.get t.a = some .tag := by simpa [beq_iff_eq] using hga
    cases htb : t.b <;> rw [htb] at hm <;> try (dsimp only [termLit] at hm; cases hm)
    rename_i kb
    dsimp only [termLit] at hm
    by_cases hkb : kb < 2^32
    · simp only [hkb, ite_true] at hm
      have hkeq : kb = k := Option.some.inj hm
      subst hkeq
      exact checkPair htag_a hkb (Or.inl ⟨rfl, htb⟩)
    · simp only [hkb, ite_false] at hm
      cases hm
  · split at hm
    · rename_i hgb
      have htag_b : s.get t.b = some .tag := by simpa [beq_iff_eq] using hgb
      cases hta : t.a <;> rw [hta] at hm <;> try (dsimp only [termLit] at hm; cases hm)
      rename_i ka
      dsimp only [termLit] at hm
      by_cases hka : ka < 2^32
      · simp only [hka, ite_true] at hm
        have hkeq : ka = k := Option.some.inj hm
        subst hkeq
        exact checkPair htag_b hka (Or.inr ⟨hta, rfl⟩)
      · simp only [hka, ite_false] at hm
        cases hm
    · cases hm

private theorem flipped_lt_iff (x y : W) :
    ((x ^^^ BitVec.ofNat 64 (2^63)).slt (y ^^^ BitVec.ofNat 64 (2^63))) = decide (x.toNat < y.toNat) := by
  have flipNat : ∀ z : W, (z ^^^ BitVec.ofNat 64 (2^63)).toInt = (z.toNat : Int) - (2^63 : Nat) := by
    intro z
    have hz := z.isLt
    have hq := Nat.xor_div_two_pow (a := z.toNat) (b := 2^63) (n := 63)
    have hm := Nat.xor_mod_two_pow (a := z.toNat) (b := 2^63) (n := 63)
    rw [show 2^63 / 2^63 = 1 from rfl] at hq
    rw [show 2^63 % 2^63 = 0 from rfl, Nat.xor_zero] at hm
    have hdiv := (Nat.div_add_mod (z.toNat ^^^ 2^63) (2^63)).symm
    have hdivz := (Nat.div_add_mod z.toNat (2^63)).symm
    have hbit : z.toNat / 2^63 = 0 ∨ z.toNat / 2^63 = 1 := by omega
    have htoNat : (z ^^^ BitVec.ofNat 64 (2^63)).toNat = z.toNat ^^^ 2^63 := by
      simp [BitVec.toNat_xor, BitVec.toNat_ofNat]
    rw [BitVec.toInt_eq_toNat_cond, htoNat]
    rcases hbit with h0 | h1
    · rw [h0] at hq
      simp only [Nat.zero_xor] at hq
      split <;> omega
    · rw [h1, Nat.xor_self] at hq
      split <;> omega
  rw [BitVec.slt_eq_decide, flipNat x, flipNat y]
  by_cases h : x.toNat < y.toNat <;> simp [h] <;> omega

private theorem flipped_le_iff (x y : W) :
    ((x ^^^ BitVec.ofNat 64 (2^63)).sle (y ^^^ BitVec.ofNat 64 (2^63))) = decide (x.toNat ≤ y.toNat) := by
  have h1 : ∀ a b : W, a.sle b = !(b.slt a) := by
    intro a b
    unfold BitVec.sle BitVec.slt
    by_cases h : b.toInt < a.toInt
    · rw [decide_eq_true h, decide_eq_false (by omega)]; rfl
    · rw [decide_eq_false h, decide_eq_true (by omega)]; rfl
  rw [h1, flipped_lt_iff]
  by_cases h : y.toNat < x.toNat
  · rw [decide_eq_true h, decide_eq_false (by omega)]; rfl
  · rw [decide_eq_false h, decide_eq_true (by omega)]; rfl

private theorem flippedByteArg_sound {s : Frame} {u x : Term}
    (h : flippedByteArg s u = some x) :
    u = .bxor x (.lit 9223372036854775808) ∧ isByteVal s x = true := by
  cases u with
  | bxor a b =>
    cases b with
    | lit n =>
      by_cases hn : n = 9223372036854775808
      · subst hn
        dsimp only [flippedByteArg] at h
        by_cases hb : isByteVal s a = true
        · simp only [hb, ite_true] at h
          have hx : a = x := Option.some.inj h
          subst hx; exact ⟨rfl, hb⟩
        · simp only [hb] at h
          cases h
      · have : flippedByteArg s (.bxor a (.lit n)) = none := by
          unfold flippedByteArg
          split
          · rename_i h1
            injection h1 with _ h2
            injection h2 with h3
            exact False.elim (hn h3)
          · rfl
        rw [this] at h; cases h
    | _ => simp [flippedByteArg] at h
  | _ => simp [flippedByteArg] at h

private theorem classifyTest_sound {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame} (hf : FrameHolds limit sp w e lv s)
    {t : Test} {bk : BranchKind} (hc : classifyTest s t = some bk) :
    match bk with
    | .tagEq k =>
      k < 2^32 ∧ ∃ tg, lv.tag = some tg ∧ tg < 2^32 ∧ t.holds sp w e = decide (tg = k)
    | .byteGt255 =>
      ∃ bw, lv.word = some bw ∧ (bw.toNat < 256 → t.holds sp w e = false)
    | .byteLt256 =>
      ∃ bw, lv.word = some bw ∧ (bw.toNat < 256 → t.holds sp w e = true)
    | .scalar st =>
      t.holds sp w e = st.holds lv.off lv.room := by
  unfold classifyTest at hc
  cases hm : matchTagEq s t with
  | some k =>
    rw [hm] at hc
    injection hc with hbk; subst hbk
    exact matchTagEq_sound hf hm
  | none =>
    rw [hm] at hc
    dsimp only at hc
    split at hc
    · rename_i hgt
      injection hc with hbk; subst hbk
      obtain ⟨⟨hfb, hb8⟩, hcases⟩ := by
        simpa only [Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq] using hgt
      obtain ⟨x, hfx⟩ := Option.isSome_iff_exists.mp hfb
      obtain ⟨htb, hbyte⟩ := flippedByteArg_sound hfx
      obtain ⟨bw, hbw, _, hsmall⟩ := isByteVal_sound hf hbyte
      refine ⟨bw, hbw, ?_⟩
      intro hlt
      have hpow : BitVec.ofNat 64 9223372036854775808 = BitVec.ofNat 64 (2^63) := rfl
      rcases hcases with ⟨hrel, ha⟩ | ⟨hrel, ha⟩
      · unfold Test.holds Rel.test
        rw [hrel, hb8, ha, htb]
        simp only [Term.eval]
        rw [hsmall hlt]
        have hlit : BitVec.ofNat 64 (255 ^^^ 9223372036854775808) =
            (255#64) ^^^ BitVec.ofNat 64 (2^63) := by decide
        rw [hlit, hpow, flipped_lt_iff]
        simp only [BitVec.toNat_ofNat, show 255 % 2^64 = 255 by decide, decide_eq_false_iff_not]
        omega
      · unfold Test.holds Rel.test
        rw [hrel, hb8, ha, htb]
        simp only [Term.eval]
        rw [hsmall hlt]
        have hlit : BitVec.ofNat 64 (256 ^^^ 9223372036854775808) =
            (256#64) ^^^ BitVec.ofNat 64 (2^63) := by decide
        rw [hlit, hpow, flipped_le_iff]
        simp only [BitVec.toNat_ofNat, show 256 % 2^64 = 256 by decide, decide_eq_false_iff_not]
        omega
    · split at hc
      · rename_i hlt_b
        injection hc with hbk; subst hbk
        obtain ⟨⟨hfa, hb8⟩, hcases⟩ := by
          simpa only [Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq] using hlt_b
        obtain ⟨x, hfx⟩ := Option.isSome_iff_exists.mp hfa
        obtain ⟨hta, hbyte⟩ := flippedByteArg_sound hfx
        obtain ⟨bw, hbw, _, hsmall⟩ := isByteVal_sound hf hbyte
        refine ⟨bw, hbw, ?_⟩
        intro hlt
        have hpow : BitVec.ofNat 64 9223372036854775808 = BitVec.ofNat 64 (2^63) := rfl
        rcases hcases with ⟨hrel, hb⟩ | ⟨hrel, hb⟩
        · unfold Test.holds Rel.test
          rw [hrel, hb8, hta, hb]
          simp only [Term.eval]
          rw [hsmall hlt]
          have hlit : BitVec.ofNat 64 (256 ^^^ 9223372036854775808) =
              (256#64) ^^^ BitVec.ofNat 64 (2^63) := by decide
          rw [hlit, hpow, flipped_lt_iff]
          simp only [BitVec.toNat_ofNat, show 256 % 2^64 = 256 by decide, decide_eq_true_eq]
          exact hlt
        · unfold Test.holds Rel.test
          rw [hrel, hb8, hta, hb]
          simp only [Term.eval]
          rw [hsmall hlt]
          have hlit : BitVec.ofNat 64 (255 ^^^ 9223372036854775808) =
              (255#64) ^^^ BitVec.ofNat 64 (2^63) := by decide
          rw [hlit, hpow, flipped_le_iff]
          simp only [BitVec.toNat_ofNat, show 255 % 2^64 = 255 by decide, decide_eq_true_eq]
          omega
      · simp only [Option.bind_eq_bind] at hc
        cases hra : reifyScalar s t.a <;> simp [hra] at hc
        cases hrb : reifyScalar s t.b <;> simp [hrb] at hc
        subst hc
        simp [Test.holds, ScalarTest.holds, reifyScalar_sound hf hra, reifyScalar_sound hf hrb]

private theorem isLow32Mask_true {m : Term} (h : isLow32Mask m = true) :
    m = .lit 4294967295 := by
  cases m <;> simp [isLow32Mask] at h
  exact congrArg Term.lit h

private theorem termLit_some {t : Term} {d : Nat} (h : termLit t = some d) :
    t = .lit d ∧ d < 2^32 := by
  cases t <;> simp [termLit] at h
  obtain ⟨hlt, rfl⟩ := h
  exact ⟨rfl, hlt⟩

private theorem ptrAddr_sound {cfg : WriterCfg} (hv : cfg.valid = true)
    {limit : Nat} (hlim : limit ≤ 2^cfg.bits)
    {sp : Nat} {w : Nat → Nat} {e : Env} {lv : LiveVals} {s : Frame}
    (hf : FrameHolds limit sp w e lv s) (hxs : lv.xs < limit)
    {a : Term} {base : Cell} {d : Nat}
    (hp : ptrAddr cfg.bits s a = some (base, d))
    (hbase_kind : base = .wrapper ∨ base = .payload) :
    ∃ p, ((base = .wrapper ∧ p = lv.xs) ∨ (base = .payload ∧ lv.payload = some p)) ∧
      p < limit ∧
      (p + d < limit → a.eval sp w e = BitVec.ofNat 64 (p + d)) := by
  have hbits_cases := (WriterCfg.valid_props hv).bits_ptr
  have resolveBase : ∀ {u : Term} (hg : s.get u = some base),
      ∃ p, ((base = .wrapper ∧ p = lv.xs) ∨ (base = .payload ∧ lv.payload = some p)) ∧
        p < limit ∧ u.eval sp w e = BitVec.ofNat 64 p := by
    intro u hg
    have hch := Frame.get_sound hf hg
    rcases hbase_kind with rfl | rfl
    · exact ⟨lv.xs, Or.inl ⟨rfl, rfl⟩, hxs, hch⟩
    · obtain ⟨q, hq, hq_lt, hq_ev⟩ := hch
      exact ⟨q, Or.inr ⟨rfl, hq⟩, hq_lt, hq_ev⟩
  have bind_some : ∀ {α β : Type} {oa : Option α} {f : α → Option β} {b : β},
      oa.bind f = some b → ∃ x, oa = some x ∧ f x = some b := by
    intro α β oa f b hb
    cases oa with | none => cases hb | some x => exact ⟨x, rfl, hb⟩
  have guard_true : ∀ {b : Bool} {u0 : Unit},
      (@guard Option _ (b = true) _ = some u0) → b = true := by
    intro b u0 hg
    cases b with | true => rfl | false => cases hg
  unfold ptrAddr at hp
  rcases hbits_cases with ⟨hb32, _⟩ | ⟨hb64, _⟩
  · simp only [hb32, beq_self_eq_true, ite_true] at hp hlim
    cases a with
    | add lhs rhs =>
      cases lhs with
      | band b m =>
        simp only [Option.bind_eq_bind, Option.pure_def] at hp
        obtain ⟨_, hm0, hp1⟩ := bind_some hp
        obtain ⟨dl, hdl0, hp2⟩ := bind_some hp1
        obtain ⟨c0, hg, hp3⟩ := bind_some hp2
        obtain ⟨rfl, rfl⟩ := Option.some.inj hp3
        obtain rfl := isLow32Mask_true (guard_true hm0)
        obtain ⟨rfl, hdl⟩ := termLit_some hdl0
        obtain ⟨p, hp_info, hp_lt, hp_ev⟩ := resolveBase hg
        refine ⟨p, hp_info, hp_lt, ?_⟩
        intro hpd
        have hstrip : ((stripLow32 b).eval sp w e).toNat < 2^32 := by
          rw [hp_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
        have hbeq := stripLow32_eq (sp := sp) (w := w) (e := e) b hstrip
        simp only [Term.eval]
        rw [hbeq, hp_ev]
        apply BitVec.eq_of_toNat_eq
        simp only [BitVec.toNat_add, BitVec.toNat_and, BitVec.toNat_ofNat]
        rw [Nat.mod_eq_of_lt (show p < 2^64 by omega),
          show 4294967295 % 2^64 = 2^32 - 1 by decide,
          Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt (show p < 2^32 by omega),
          Nat.mod_eq_of_lt (show d < 2^64 by omega),
          Nat.mod_eq_of_lt (show p + d < 2^64 by omega)]
      | _ => simp at hp
    | band inner m =>
      simp only [Option.bind_eq_bind, Option.pure_def] at hp
      obtain ⟨_, hm0, hp1⟩ := bind_some hp
      obtain rfl := isLow32Mask_true (guard_true hm0)
      have finishZero : ∀ (u : Term) (hstrip_eq : stripLow32 inner = u)
          (hg : s.get u = some base) (hd0 : d = 0),
          ∃ p, ((base = .wrapper ∧ p = lv.xs) ∨ (base = .payload ∧ lv.payload = some p)) ∧
            p < limit ∧ (p + d < limit → (Term.band inner (.lit 4294967295)).eval sp w e = BitVec.ofNat 64 (p + d)) := by
        intro u hstrip_eq hg hd0
        subst hd0
        obtain ⟨p, hp_info, hp_lt, hp_ev⟩ := resolveBase hg
        refine ⟨p, hp_info, hp_lt, ?_⟩
        intro _
        have hst : stripLow32 (.band inner (.lit 4294967295)) = u := hstrip_eq
        have hlt32 : ((stripLow32 (.band inner (.lit 4294967295))).eval sp w e).toNat < 2^32 := by
          rw [hst, hp_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
        rw [stripLow32_eq (.band inner (.lit 4294967295)) hlt32, hst, hp_ev, Nat.add_zero]
      cases hsi : stripLow32 inner with
      | add lhs rhs =>
        rw [hsi] at hp1
        dsimp only at hp1
        cases htr : termLit rhs with
        | some dl =>
          rw [htr] at hp1
          dsimp only at hp1
          obtain ⟨c0, hg, hp2⟩ := bind_some hp1
          obtain ⟨rfl, rfl⟩ := Option.some.inj hp2
          obtain ⟨rfl, hdl⟩ := termLit_some htr
          obtain ⟨p, hp_info, hp_lt, hp_ev⟩ := resolveBase hg
          refine ⟨p, hp_info, hp_lt, ?_⟩
          intro hpd
          have hlhs_lt : ((stripLow32 lhs).eval sp w e).toNat < 2^32 := by
            rw [hp_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
          have hlhs_eq := stripLow32_eq (sp := sp) (w := w) (e := e) lhs hlhs_lt
          have hadd_ev : (Term.add lhs (.lit d)).eval sp w e = BitVec.ofNat 64 (p + d) := by
            simp only [Term.eval, hlhs_eq, hp_ev]
            rw [← BitVec.ofNat_add]
          have hinner_lt : ((stripLow32 inner).eval sp w e).toNat < 2^32 := by
            rw [hsi, hadd_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
          have hinner_eq := stripLow32_eq (sp := sp) (w := w) (e := e) inner hinner_lt
          simp only [Term.eval]
          rw [hinner_eq, hsi, hadd_ev]
          apply BitVec.eq_of_toNat_eq
          simp only [BitVec.toNat_and, BitVec.toNat_ofNat]
          rw [Nat.mod_eq_of_lt (show p + d < 2^64 by omega),
            show 4294967295 % 2^64 = 2^32 - 1 by decide,
            Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt (by omega)]
        | none =>
          rw [htr] at hp1
          dsimp only at hp1
          cases htl : termLit lhs with
          | none => rw [htl] at hp1; cases hp1
          | some dl =>
            rw [htl] at hp1
            dsimp only at hp1
            obtain ⟨c0, hg, hp2⟩ := bind_some hp1
            obtain ⟨rfl, rfl⟩ := Option.some.inj hp2
            obtain ⟨rfl, hdl⟩ := termLit_some htl
            obtain ⟨p, hp_info, hp_lt, hp_ev⟩ := resolveBase hg
            refine ⟨p, hp_info, hp_lt, ?_⟩
            intro hpd
            have hrhs_lt : ((stripLow32 rhs).eval sp w e).toNat < 2^32 := by
              rw [hp_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
            have hrhs_eq := stripLow32_eq (sp := sp) (w := w) (e := e) rhs hrhs_lt
            have hadd_ev : (Term.add (.lit d) rhs).eval sp w e = BitVec.ofNat 64 (p + d) := by
              simp only [Term.eval, hrhs_eq, hp_ev]
              rw [← BitVec.ofNat_add, Nat.add_comm]
            have hinner_lt : ((stripLow32 inner).eval sp w e).toNat < 2^32 := by
              rw [hsi, hadd_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
            have hinner_eq := stripLow32_eq (sp := sp) (w := w) (e := e) inner hinner_lt
            simp only [Term.eval]
            rw [hinner_eq, hsi, hadd_ev]
            apply BitVec.eq_of_toNat_eq
            simp only [BitVec.toNat_and, BitVec.toNat_ofNat]
            rw [Nat.mod_eq_of_lt (show p + d < 2^64 by omega),
              show 4294967295 % 2^64 = 2^32 - 1 by decide,
              Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt (by omega)]
      | arg _ | lit _ | frame _ | image _ | plus _ _ | read _ | result _ | fresh _
      | sub _ _ | mul _ _ | band _ _ | bor _ _ | bxor _ _ | shl _ _ | shr _ _
      | pick _ _ _ _ _ _ =>
        rw [hsi] at hp1
        dsimp only at hp1
        obtain ⟨c0, hg, hp2⟩ := bind_some hp1
        obtain ⟨rfl, rfl⟩ := Option.some.inj hp2
        exact finishZero _ hsi hg rfl
    | _ => simp at hp
  · have hne32 : (cfg.bits == 32) = false := by rw [hb64]; decide
    simp only [hne32, Bool.false_eq_true, ite_false] at hp
    rw [hb64] at hlim
    cases a with
    | plus b disp =>
      simp only [Option.bind_eq_bind, Option.pure_def] at hp
      obtain ⟨_, hdisp0, hp1⟩ := bind_some hp
      obtain ⟨c0, hg, hp2⟩ := bind_some hp1
      obtain ⟨rfl, rfl⟩ := Option.some.inj hp2
      have hdisp := guard_true hdisp0
      simp only [Bool.and_eq_true, decide_eq_true_eq] at hdisp
      obtain ⟨p, hp_info, hp_lt, hp_ev⟩ := resolveBase hg
      refine ⟨p, hp_info, hp_lt, ?_⟩
      intro _
      simp only [Term.eval, hp_ev]
      have hd_eq : BitVec.ofInt 64 disp = BitVec.ofNat 64 disp.toNat := by
        have : disp = (disp.toNat : Int) := (Int.toNat_of_nonneg hdisp.1).symm
        rw [this]; rfl
      rw [hd_eq, ← BitVec.ofNat_add]
    | add b rhs =>
      simp only [Option.bind_eq_bind, Option.pure_def] at hp
      obtain ⟨dl, hdl0, hp1⟩ := bind_some hp
      obtain ⟨c0, hg, hp2⟩ := bind_some hp1
      obtain ⟨rfl, rfl⟩ := Option.some.inj hp2
      obtain ⟨rfl, _⟩ := termLit_some hdl0
      obtain ⟨p, hp_info, hp_lt, hp_ev⟩ := resolveBase hg
      refine ⟨p, hp_info, hp_lt, ?_⟩
      intro _
      simp only [Term.eval, hp_ev, ← BitVec.ofNat_add]
    | arg _ | lit _ | frame _ | image _ | read _ | result _ | fresh _
    | sub _ _ | mul _ _ | band _ _ | bor _ _ | bxor _ _ | shl _ _ | shr _ _
    | pick _ _ _ _ _ _ =>
      simp only [Option.bind_eq_bind, Option.pure_def] at hp
      obtain ⟨c0, hg, hp1⟩ := bind_some hp
      obtain ⟨rfl, rfl⟩ := Option.some.inj hp1
      obtain ⟨p, hp_info, hp_lt, hp_ev⟩ := resolveBase hg
      exact ⟨p, hp_info, hp_lt, fun _ => by simpa using hp_ev⟩

private theorem isDstAtOff_sound {cfg : WriterCfg} (hv : cfg.valid = true)
    {limit : Nat} (hlim : limit ≤ 2^cfg.bits)
    {sp : Nat} {w : Nat → Nat} {e : Env} {lv : LiveVals} {s : Frame}
    (hf : FrameHolds limit sp w e lv s)
    (hdst_lt : lv.dst + lv.off.toNat < limit)
    (hoff_lt : lv.off.toNat < 2^31)
    {a : Term} (hd : isDstAtOff cfg.bits s a = true) :
    a.eval sp w e = BitVec.ofNat 64 (lv.dst + lv.off.toNat) := by
  have hbits_cases := (WriterCfg.valid_props hv).bits_ptr
  have hdst_off_add : BitVec.ofNat 64 lv.dst + lv.off = BitVec.ofNat 64 (lv.dst + lv.off.toNat) := by
    rw [BitVec.ofNat_add, BitVec.ofNat_toNat, BitVec.setWidth_eq]
  have hoff_dst_add : lv.off + BitVec.ofNat 64 lv.dst = BitVec.ofNat 64 (lv.dst + lv.off.toNat) := by
    rw [BitVec.add_comm, hdst_off_add]
  unfold isDstAtOff at hd
  rcases hbits_cases with ⟨hb32, _⟩ | ⟨hb64, _⟩
  · simp only [hb32, beq_self_eq_true, ite_true] at hd hlim
    cases a with
    | band inner m =>
      dsimp only at hd
      simp only [Bool.and_eq_true] at hd
      obtain ⟨hm0, hd_unfold⟩ := hd
      obtain rfl := isLow32Mask_true hm0
      cases hsi : stripLow32 inner with
      | add lhs rhs =>
        rw [hsi] at hd_unfold
        simp only [Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at hd_unfold
        have hpair : (Term.add lhs rhs).eval sp w e = BitVec.ofNat 64 (lv.dst + lv.off.toNat) := by
          rcases hd_unfold with ⟨hca, hcb⟩ | ⟨hcb, hca⟩
          · have ha_ev : (stripLow32 lhs).eval sp w e = BitVec.ofNat 64 lv.dst :=
              Frame.get_sound hf hca
            have hb_ev : (stripLow32 rhs).eval sp w e = lv.off :=
              reifyScalar_sound hf hcb
            have ha_lt : ((stripLow32 lhs).eval sp w e).toNat < 2^32 := by
              rw [ha_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
            have hb_lt : ((stripLow32 rhs).eval sp w e).toNat < 2^32 := by
              rw [hb_ev]; omega
            simp only [Term.eval, stripLow32_eq lhs ha_lt, stripLow32_eq rhs hb_lt, ha_ev, hb_ev,
              hdst_off_add]
          · have hb_ev : (stripLow32 rhs).eval sp w e = BitVec.ofNat 64 lv.dst :=
              Frame.get_sound hf hcb
            have ha_ev : (stripLow32 lhs).eval sp w e = lv.off :=
              reifyScalar_sound hf hca
            have ha_lt : ((stripLow32 lhs).eval sp w e).toNat < 2^32 := by
              rw [ha_ev]; omega
            have hb_lt : ((stripLow32 rhs).eval sp w e).toNat < 2^32 := by
              rw [hb_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
            simp only [Term.eval, stripLow32_eq lhs ha_lt, stripLow32_eq rhs hb_lt, ha_ev, hb_ev,
              hoff_dst_add]
        have hinner_lt : ((stripLow32 inner).eval sp w e).toNat < 2^32 := by
          rw [hsi, hpair, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]; omega
        simp only [Term.eval, stripLow32_eq inner hinner_lt, hsi, hpair]
        apply BitVec.eq_of_toNat_eq
        simp only [BitVec.toNat_and, BitVec.toNat_ofNat]
        rw [Nat.mod_eq_of_lt (show lv.dst + lv.off.toNat < 2^64 by omega),
          show 4294967295 % 2^64 = 2^32 - 1 by decide,
          Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt (by omega)]
      | _ => rw [hsi] at hd_unfold; cases hd_unfold
    | _ => simp at hd
  · have hne32 : (cfg.bits == 32) = false := by rw [hb64]; decide
    simp only [hne32, Bool.false_eq_true, ite_false] at hd
    cases a with
    | add lhs rhs =>
      simp only [Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at hd
      rcases hd with ⟨hca, hcb⟩ | ⟨hcb, hca⟩
      · have ha_ev : lhs.eval sp w e = BitVec.ofNat 64 lv.dst := Frame.get_sound hf hca
        have hb_ev : rhs.eval sp w e = lv.off := reifyScalar_sound hf hcb
        simp only [Term.eval, ha_ev, hb_ev, hdst_off_add]
      · have hb_ev : rhs.eval sp w e = BitVec.ofNat 64 lv.dst := Frame.get_sound hf hcb
        have ha_ev : lhs.eval sp w e = lv.off := reifyScalar_sound hf hca
        simp only [Term.eval, ha_ev, hb_ev, hoff_dst_add]
    | _ => simp at hd

private theorem frameHolds_step_load {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv lv' : LiveVals} {s : Frame} (hf : FrameHolds limit sp w e lv s)
    (hlv : lv'.arena = lv.arena ∧ lv'.xs = lv.xs ∧ lv'.dst = lv.dst ∧
      lv'.off = lv.off ∧ lv'.room = lv.room ∧ lv'.selfRet = lv.selfRet ∧
      (∀ q, lv.payload = some q → lv'.payload = some q) ∧
      (∀ cp, lv.child = some cp → lv'.child = some cp) ∧
      (∀ tg, lv.tag = some tg → lv'.tag = some tg) ∧
      (∀ bw, lv.word = some bw → lv'.word = some bw))
    (k : Nat) (x : W) (c : Cell)
    (hcell_mask : CellHolds limit sp (fun j => if j = s.sites.length then k else w j)
      (stepEnv e s.sites.length x) lv' (s.sites.length + 1) (x &&& mask k) c)
    (hcell_raw : CellHolds limit sp (fun j => if j = s.sites.length then k else w j)
      (stepEnv e s.sites.length x) lv' (s.sites.length + 1) x c) :
    FrameHolds limit sp (fun j => if j = s.sites.length then k else w j)
      (stepEnv e s.sites.length x) lv' { s with loaded := true, sites := s.sites ++ [some c] } := by
  have liftCell : ∀ {site' : Nat} {v : W} {cell : Cell},
      s.sites.length ≤ site' →
      (∀ sc, cell = .scratch sc → sc ≠ s.sites.length) →
      CellHolds limit sp w e lv s.sites.length v cell →
      CellHolds limit sp (fun j => if j = s.sites.length then k else w j)
        (stepEnv e s.sites.length x) lv' site' v cell := by
    intro site' v cell hle hneq hch
    cases cell <;> simp only [CellHolds] at hch ⊢
    case arena => rw [hlv.1]; exact hch
    case scratch sc =>
      have hne := hneq sc rfl
      exact ⟨by omega, by simp [stepEnv, hne, hch.2]⟩
    case wrapper => rw [hlv.2.1]; exact hch
    case dst => rw [hlv.2.2.1]; exact hch
    case payload => obtain ⟨q, hq, hlt, hv⟩ := hch; exact ⟨q, hlv.2.2.2.2.2.2.1 q hq, hlt, hv⟩
    case child => obtain ⟨cp, hcp, hlt, hv⟩ := hch; exact ⟨cp, hlv.2.2.2.2.2.2.2.1 cp hcp, hlt, hv⟩
    case tag => obtain ⟨tg, htg, hlt, hv⟩ := hch; exact ⟨tg, hlv.2.2.2.2.2.2.2.2.1 tg htg, hlt, hv⟩
    case byteWord => obtain ⟨bw, hbw, h1, h2⟩ := hch; exact ⟨bw, hlv.2.2.2.2.2.2.2.2.2 bw hbw, h1, h2⟩
    case selfRet => obtain ⟨rv, hrv, hv⟩ := hch; exact ⟨rv, hlv.2.2.2.2.2.1 ▸ hrv, hv⟩
    case scalar se => rw [hlv.2.2.2.1, hlv.2.2.2.2.1]; exact hch
  refine ⟨?_, ?_, fun h => by simp at h⟩
  · intro r cell hr
    have hch := hf.1 r cell hr
    refine liftCell (by simp) ?_ hch
    intro sc hsc; subst hsc
    simp only [CellHolds] at hch; omega
  · intro i cell hi
    rw [List.getElem?_append] at hi
    split at hi
    · rename_i hlt
      have ⟨hc1, hc2⟩ := hf.2.1 i cell hi
      have hne : i ≠ s.sites.length := by omega
      simp only [stepEnv, hne, ite_false]
      have hsc_ne : ∀ sc, cell = .scratch sc → sc ≠ s.sites.length := by
        intro sc hsc; subst hsc; simp only [CellHolds] at hc1; omega
      exact ⟨liftCell (by simp) hsc_ne hc1, liftCell (by simp) hsc_ne hc2⟩
    · rename_i hge
      cases hd_sub : i - s.sites.length with
      | succ d => rw [hd_sub] at hi; simp at hi
      | zero =>
        have hieq : i = s.sites.length := by omega
        subst hieq
        simp only [Nat.sub_self, List.getElem?_cons_zero, Option.some.injEq] at hi
        subst hi
        simp only [stepEnv, ite_true, List.length_append, List.length_singleton]
        exact ⟨hcell_mask, hcell_raw⟩

private theorem frameHolds_step_quiet {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame}
    (hf : FrameHolds limit sp w e lv s) (newScopes : List (Nat × Bool)) (x : W) (optC : Option Cell)
    (hopt : match optC with
      | none => True
      | some (.scratch sc) => sc < s.sites.length + 1 ∧ sc = s.sites.length
      | _ => False) :
    FrameHolds limit sp (fun j => if j = s.sites.length then 8 else w j)
      (stepEnv e s.sites.length x) lv
      { s with scopes := newScopes, sites := s.sites ++ [optC] } := by
  have liftCell : ∀ {v : W} {cell : Cell},
      (∀ sc, cell = .scratch sc → sc ≠ s.sites.length) →
      CellHolds limit sp w e lv s.sites.length v cell →
      CellHolds limit sp (fun j => if j = s.sites.length then 8 else w j)
        (stepEnv e s.sites.length x) lv (s.sites.length + 1) v cell := by
    intro v cell hneq hch
    cases cell <;> simp only [CellHolds] at hch ⊢
    case scratch sc =>
      have hne := hneq sc rfl
      exact ⟨by omega, by simp [stepEnv, hne, hch.2]⟩
    all_goals exact hch
  refine ⟨?_, ?_, hf.2.2⟩
  · intro r cell hr
    have hch := hf.1 r cell hr
    simp only [List.length_append, List.length_singleton]
    refine liftCell ?_ hch
    intro sc hsc; subst hsc; simp only [CellHolds] at hch; omega
  · intro i cell hi
    simp only [List.length_append, List.length_singleton]
    rw [List.getElem?_append] at hi
    split at hi
    · rename_i hlt
      have ⟨hc1, hc2⟩ := hf.2.1 i cell hi
      have hne : i ≠ s.sites.length := by omega
      simp only [stepEnv, hne, ite_false]
      have hsc_ne : ∀ sc, cell = .scratch sc → sc ≠ s.sites.length := by
        intro sc hsc; subst hsc; simp only [CellHolds] at hc1; omega
      exact ⟨liftCell hsc_ne hc1, liftCell hsc_ne hc2⟩
    · rename_i hge
      cases hd_sub : i - s.sites.length with
      | succ d => rw [hd_sub] at hi; simp at hi
      | zero =>
        have hieq : i = s.sites.length := by omega
        subst hieq
        have hieq : optC = some cell := by
          simpa only [Nat.sub_self, List.getElem?_cons_zero, Option.some.injEq] using hi
        rw [hieq] at hopt
        cases cell with
        | scratch sc =>
          dsimp only at hopt
          obtain ⟨hlt_sc, rfl⟩ := hopt
          have hmask8 : x &&& mask 8 = x := by
            rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]
          have hite_w : (if s.sites.length = s.sites.length then 8 else w s.sites.length) = 8 := by simp
          have hite_e : (if s.sites.length = s.sites.length then x else e.oracle s.sites.length) = x := by simp
          dsimp only [stepEnv, CellHolds]
          rw [hite_e, hite_w, hmask8]
          exact ⟨⟨hlt_sc, rfl⟩, ⟨hlt_sc, rfl⟩⟩
        | _ =>
          exact False.elim hopt

private theorem frameHolds_step_none {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame} (hf : FrameHolds limit sp w e lv s) :
    FrameHolds limit sp (fun j => if j = s.sites.length then 8 else w j)
      e lv { s with stored := true, sites := s.sites ++ [none] } := by
  have liftCell : ∀ {v : W} {cell : Cell},
      CellHolds limit sp w e lv s.sites.length v cell →
      CellHolds limit sp (fun j => if j = s.sites.length then 8 else w j)
        e lv (s.sites.length + 1) v cell := by
    intro v cell hch
    cases cell <;> simp only [CellHolds] at hch ⊢
    case scratch sc => exact ⟨by omega, hch.2⟩
    all_goals exact hch
  refine ⟨?_, ?_, hf.2.2⟩
  · intro r cell hr
    simp only [List.length_append, List.length_singleton]
    exact liftCell (hf.1 r cell hr)
  · intro i cell hi
    simp only [List.length_append, List.length_singleton]
    rw [List.getElem?_append] at hi
    split at hi
    · rename_i hlt
      have hne : i ≠ s.sites.length := by omega
      simp only [hne, ite_false]
      have ⟨hc1, hc2⟩ := hf.2.1 i cell hi
      exact ⟨liftCell hc1, liftCell hc2⟩
    · rename_i hge
      cases hd_sub : i - s.sites.length with
      | succ d => rw [hd_sub] at hi; simp at hi
      | zero =>
        have hieq : i = s.sites.length := by omega
        subst hieq
        simp at hi

private theorem mask_of_lt_ptr {ptrBytes z : Nat}
    (hp : ptrBytes = 4 ∨ ptrBytes = 8) (hz : z < 2^(8 * ptrBytes)) :
    BitVec.ofNat 64 z &&& mask ptrBytes = BitVec.ofNat 64 z := by
  rcases hp with rfl | rfl
  · apply BitVec.eq_of_toNat_eq
    rw [show mask 4 = BitVec.ofNat 64 (2^32 - 1) by decide]
    simp only [BitVec.toNat_and, BitVec.toNat_ofNat]
    rw [Nat.mod_eq_of_lt (show z < 2^64 by omega),
      show (2^32 - 1) % 2^64 = 2^32 - 1 by decide,
      Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt hz]
  · rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]

private theorem execRec_push_site {R Wset : W → Prop} {selfId : Int} {quiet : List Int}
    {sp : Nat} {regs : List Nat} {root t : Tree} {e : Env} {s : Frame} {c : Option Cell}
    {w : Nat → Nat} {m : Heap} {post : W → Heap → Prop}
    (h : ExecRec R Wset selfId quiet sp regs root t e (s.sites ++ [c]).length w m post) :
    ExecRec R Wset selfId quiet sp regs root t e (s.sites.length + 1) w m post := by
  simpa only [List.length_append, List.length_singleton] using h

private theorem refuse_path_sound {cfg : WriterCfg} (hv : cfg.valid = true)
    {limit : Nat} {R : W → Prop} {root : Tree} (t : Tree) :
    ∀ (s : Frame) (e : Env) (w : Nat → Nat) (now : Heap) (lv : LiveVals),
      s.loaded = false → s.stored = false → s.recursed = false →
      FrameHolds limit cfg.sp w e lv s →
      (followWriter cfg false t s).eval lv.off lv.room = .refuse →
      ExecRec R (fun _ => False) cfg.selfId cfg.quiet cfg.sp cfg.regs root t
        e s.sites.length w now
        (fun ret last => ret = BitVec.ofInt 64 (-1) ∧ Agree R last now) := by
  have hvc := WriterCfg.valid_props hv
  have hself_ne : cfg.selfId ≠ cfg.createId ∧ cfg.selfId ≠ cfg.setId ∧ cfg.selfId ≠ cfg.releaseId :=
    ⟨hvc.self_ne_create, hvc.self_ne_set, hvc.self_ne_release⟩
  induction t with
  | halt | stuck _ =>
    intro s _ _ _ lv _ _ _ _ hev
    simp [followWriter, WriterPlan.eval] at hev
  | ret v =>
    intro s e w now lv hnl hns hnr hf hev
    unfold followWriter at hev
    split at hev
    · cases hev
    · simp only [hns, hnr, hnl, Bool.not_false, Bool.and_self, ite_true] at hev
      split at hev
      · cases hev
      · rename_i hreify
        exact .ret ⟨by rw [reifyScalar_sound hf hreify]; rfl, Agree.refl now⟩
      · cases hev
  | step ev rest ih =>
    intro s e w now lv hnl hns hnr hf hev
    unfold followWriter at hev
    cases hstep : stepFrame cfg false s ev with
    | none => rw [hstep] at hev; cases hev
    | some pair =>
      rw [hstep] at hev
      rcases pair with ⟨cell, u⟩
      dsimp only at hev
      cases stepFrame_inv hstep with
      | loadWrapper _ _ _ | loadTag _ _ _ =>
        exfalso
        exact not_refuse_of_flags cfg false lv.off lv.room rest _ (Or.inl rfl) hev
      | loadChild hb _ _ _ | loadWord hb _ _ _ _ | storeByte hb _ _ _ _
      | callSelf hb _ _ _ _ _ _ _ _ _ _ =>
        cases hb
      | callCreate _ _ _ _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hself_ne.1) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [(s.sites.length, false)] x (some (.scratch s.sites.length))
          ⟨Nat.lt_succ_self _, rfl⟩
        exact execRec_push_site ((ih { s with scopes := [(s.sites.length, false)], sites := s.sites ++ [some (.scratch s.sites.length)] }
          _ _ m' lv hnl hns hnr hf' hev).mono
          (fun rv last ⟨hrv, hlast⟩ => ⟨hrv, hlast.trans same⟩))
      | @callSet _ sc _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hself_ne.2.1) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [(sc, true)] x none trivial
        exact execRec_push_site ((ih { s with scopes := [(sc, true)], sites := s.sites ++ [none] }
          _ _ m' lv hnl hns hnr hf' hev).mono
          (fun rv last ⟨hrv, hlast⟩ => ⟨hrv, hlast.trans same⟩))
      | callRelease _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hself_ne.2.2) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [] x none trivial
        exact execRec_push_site ((ih { s with scopes := [], sites := s.sites ++ [none] }
          _ _ m' lv hnl hns hnr hf' hev).mono
          (fun rv last ⟨hrv, hlast⟩ => ⟨hrv, hlast.trans same⟩))
  | branch c yes no ihy ihn =>
    intro s e w now lv hnl hns hnr hf hev
    unfold followWriter at hev
    cases hcl : classifyTest s c with
    | none => rw [hcl] at hev; simp [WriterPlan.eval] at hev
    | some bk =>
      rw [hcl] at hev
      have hcs := classifyTest_sound hf hcl
      cases bk with
      | tagEq k =>
        obtain ⟨_, tg, htg, _⟩ := hcs
        rw [(hf.2.2 hnl).2.2.1] at htg; cases htg
      | byteGt255 =>
        obtain ⟨bw, hbw, _⟩ := hcs
        rw [(hf.2.2 hnl).2.2.2] at hbw; cases hbw
      | byteLt256 =>
        obtain ⟨bw, hbw, _⟩ := hcs
        rw [(hf.2.2 hnl).2.2.2] at hbw; cases hbw
      | scalar st =>
        dsimp only at hcs hev
        split at hev
        · simp [WriterPlan.eval] at hev
        · split at hev
          · rename_i hsame
            cases hch : c.holds cfg.sp w e with
            | true => exact .branchYes hch (ihy s e w now lv hnl hns hnr hf hev)
            | false =>
              have hpy : followWriter cfg false yes s = followWriter cfg false no s := by
                simpa [beq_iff_eq] using hsame
              exact .branchNo hch (ihn s e w now lv hnl hns hnr hf (hpy ▸ hev))
          · simp only [WriterPlan.eval] at hev
            cases hch : c.holds cfg.sp w e with
            | true =>
              rw [hcs] at hch; simp [hch] at hev
              exact .branchYes (hcs.trans hch) (ihy s e w now lv hnl hns hnr hf hev)
            | false =>
              rw [hcs] at hch; simp [hch] at hev
              exact .branchNo (hcs.trans hch) (ihn s e w now lv hnl hns hnr hf hev)

set_option maxHeartbeats 800000 in
private theorem terminal_path_sound {cfg : WriterCfg} (hv : cfg.valid = true)
    {limit : Nat} (hlim : limit ≤ 2^cfg.bits)
    {m : HaleMemory.Bytes} {imgSpan dstSpan : HaleMemory.Span}
    (himg : imgSpan.stop ≤ limit)
    {q tag : Nat} (hwrap : FieldAt m imgSpan outPtr cfg.ptrBytes q)
    (htag : FieldAt m imgSpan q 4 tag) (htag_ne : tag ≠ cfg.byteTag) (htag_lt : tag < 2^32)
    {Wset : W → Prop} {root : Tree} (t : Tree) :
    ∀ (s : Frame) (e : Env) (w : Nat → Nat) (now : Heap) (lv : LiveVals),
      s.stored = false → s.recursed = false →
      lv.xs = outPtr →
      (∀ q', lv.payload = some q' → q' = q) →
      (∀ tg', lv.tag = some tg' → tg' = tag) →
      Agree (UnionSpan imgSpan dstSpan) now (heap m) →
      FrameHolds limit cfg.sp w e lv s →
      (followWriter cfg false t s).eval lv.off lv.room = .stop →
      ExecRec (UnionSpan imgSpan dstSpan) Wset cfg.selfId cfg.quiet cfg.sp cfg.regs root t
        e s.sites.length w now
        (fun ret last => ret = 0#64 ∧ Agree (UnionSpan imgSpan dstSpan) last (heap m)) := by
  have hvc := WriterCfg.valid_props hv
  have hbits_le : cfg.bits ≤ 64 ∧ (cfg.ptrBytes = 4 ∨ cfg.ptrBytes = 8) ∧ cfg.bits = 8 * cfg.ptrBytes := by
    rcases hvc.bits_ptr with ⟨h1, h2⟩ | ⟨h1, h2⟩ <;> omega
  have hlim64 : limit ≤ 2^64 :=
    Nat.le_trans hlim (Nat.pow_le_pow_right (by omega) hbits_le.1)
  have hself_ne : cfg.selfId ≠ cfg.createId ∧ cfg.selfId ≠ cfg.setId ∧ cfg.selfId ≠ cfg.releaseId :=
    ⟨hvc.self_ne_create, hvc.self_ne_set, hvc.self_ne_release⟩
  have hout_lt : outPtr < limit := by
    have := hwrap.1; have hp0 : 0 < cfg.ptrBytes := by rcases hbits_le.2.1 with h | h <;> omega
    simp only [HaleMemory.Span.stop] at himg
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega
  have hq_lt : q < limit := by
    have := htag.1
    simp only [HaleMemory.Span.stop] at himg
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega
  induction t with
  | halt | stuck _ =>
    intro s _ _ _ lv _ _ _ _ _ _ _ hev
    simp [followWriter, WriterPlan.eval] at hev
  | ret v =>
    intro s e w now lv hns hnr _ _ _ hnow hf hev
    unfold followWriter at hev
    split at hev
    · cases hev
    · simp only [hns, hnr, Bool.not_false, Bool.and_self, ite_true] at hev
      split at hev
      · rename_i hreify
        exact .ret ⟨by rw [reifyScalar_sound hf hreify]; rfl, hnow⟩
      · split at hev <;> cases hev
      · cases hev
  | step ev rest ih =>
    intro s e w now lv hns hnr hxs hpay htg hnow hf hev
    unfold followWriter at hev
    cases hstep : stepFrame cfg false s ev with
    | none => rw [hstep] at hev; cases hev
    | some pair =>
      rw [hstep] at hev
      rcases pair with ⟨cell, u⟩
      dsimp only at hev
      cases stepFrame_inv hstep with
      | loadChild hb _ _ _ | loadWord hb _ _ _ _ | storeByte hb _ _ _ _
      | callSelf hb _ _ _ _ _ _ _ _ _ _ =>
        cases hb
      | @loadWrapper a hpa _ _ =>
        obtain ⟨p, hp_which, _, hp_ev⟩ :=
          ptrAddr_sound hv hlim hf (hxs ▸ hout_lt) hpa (Or.inl rfl)
        have hp_eq : p = outPtr := by
          rcases hp_which with ⟨_, h⟩ | ⟨h, _⟩; exact h.trans hxs; cases h
        subst hp_eq
        have ha_ev : a.eval cfg.sp w e = BitVec.ofNat 64 p := by
          simpa using hp_ev (by simpa using hout_lt)
        have hcov := covers_union_left (dstSpan := dstSpan) hwrap.1
          (by simp only [HaleMemory.Span.stop] at himg ⊢; omega)
        rw [← ha_ev] at hcov
        refine .load hcov ?_
        have hload_val : now.load (a.eval cfg.sp w e) cfg.ptrBytes = BitVec.ofNat 64 q := by
          rw [hnow.load hcov, ha_ev, heap_load_at m (by
            have := hwrap.1; simp only [HaleMemory.Span.stop] at himg
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega),
            hwrap.2]
        rw [hload_val]
        let lv' := { lv with payload := some q }
        have hq_mask : BitVec.ofNat 64 q &&& mask cfg.ptrBytes = BitVec.ofNat 64 q :=
          mask_of_lt_ptr hbits_le.2.1 (by rw [← hbits_le.2.2]; exact Nat.lt_of_lt_of_le hq_lt hlim)
        have hf' := frameHolds_step_load (lv' := lv') hf
          ⟨rfl, rfl, rfl, rfl, rfl, rfl,
            fun q' hq' => congrArg some (hpay q' hq').symm,
            fun _ h => h, fun _ h => h, fun _ h => h⟩
          cfg.ptrBytes (BitVec.ofNat 64 q) .payload
          ⟨q, rfl, hq_lt, hq_mask⟩ ⟨q, rfl, hq_lt, rfl⟩
        exact execRec_push_site (ih { s with loaded := true, sites := s.sites ++ [some .payload] }
          _ _ now lv' hns hnr hxs (fun _ h => (Option.some.inj h).symm) htg hnow hf' hev)
      | @loadTag a hpa _ _ =>
        obtain ⟨p, hp_which, _, hp_ev⟩ :=
          ptrAddr_sound hv hlim hf (hxs ▸ hout_lt) hpa (Or.inr rfl)
        have hp_eq : p = q := by
          rcases hp_which with ⟨h, _⟩ | ⟨_, h⟩; cases h; exact hpay p h
        subst hp_eq
        have ha_ev : a.eval cfg.sp w e = BitVec.ofNat 64 p := by
          simpa using hp_ev (by simpa using hq_lt)
        have hcov := covers_union_left (dstSpan := dstSpan) htag.1
          (by simp only [HaleMemory.Span.stop] at himg ⊢; omega)
        rw [← ha_ev] at hcov
        refine .load hcov ?_
        have hload_val : now.load (a.eval cfg.sp w e) 4 = BitVec.ofNat 64 tag := by
          rw [hnow.load hcov, ha_ev, heap_load_at m (by
            have := htag.1; simp only [HaleMemory.Span.stop] at himg
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega),
            htag.2]
        rw [hload_val]
        let lv' := { lv with tag := some tag }
        have ht_mask : BitVec.ofNat 64 tag &&& mask 4 = BitVec.ofNat 64 tag :=
          mask_of_lt_ptr (Or.inl rfl) htag_lt
        have hf' := frameHolds_step_load (lv' := lv') hf
          ⟨rfl, rfl, rfl, rfl, rfl, rfl,
            fun _ h => h, fun _ h => h,
            fun tg' htg' => congrArg some (htg tg' htg').symm, fun _ h => h⟩
          4 (BitVec.ofNat 64 tag) .tag
          ⟨tag, rfl, htag_lt, ht_mask⟩ ⟨tag, rfl, htag_lt, rfl⟩
        exact execRec_push_site (ih { s with loaded := true, sites := s.sites ++ [some .tag] }
          _ _ now lv' hns hnr hxs hpay (fun _ h => (Option.some.inj h).symm) hnow hf' hev)
      | callCreate _ _ _ _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hself_ne.1) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [(s.sites.length, false)] x (some (.scratch s.sites.length))
          ⟨Nat.lt_succ_self _, rfl⟩
        exact execRec_push_site (ih { s with scopes := [(s.sites.length, false)], sites := s.sites ++ [some (.scratch s.sites.length)] }
          _ _ m' lv hns hnr hxs hpay htg (same.trans hnow) hf' hev)
      | @callSet _ sc _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hself_ne.2.1) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [(sc, true)] x none trivial
        exact execRec_push_site (ih { s with scopes := [(sc, true)], sites := s.sites ++ [none] }
          _ _ m' lv hns hnr hxs hpay htg (same.trans hnow) hf' hev)
      | callRelease _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hself_ne.2.2) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [] x none trivial
        exact execRec_push_site (ih { s with scopes := [], sites := s.sites ++ [none] }
          _ _ m' lv hns hnr hxs hpay htg (same.trans hnow) hf' hev)
  | branch c yes no ihy ihn =>
    intro s e w now lv hns hnr hxs hpay htg hnow hf hev
    unfold followWriter at hev
    cases hcl : classifyTest s c with
    | none => rw [hcl] at hev; simp [WriterPlan.eval] at hev
    | some bk =>
      rw [hcl] at hev
      have hcs := classifyTest_sound hf hcl
      cases bk with
      | byteGt255 => simp [WriterPlan.eval] at hev
      | byteLt256 => simp [WriterPlan.eval] at hev
      | tagEq k =>
        obtain ⟨_, tg, htg_some, _, hch_eq⟩ := hcs
        have htg_eq := htg tg htg_some
        subst htg_eq
        dsimp only at hev
        by_cases hk : k == cfg.byteTag
        · simp only [hk, ite_true] at hev
          have hkeq : k = cfg.byteTag := by simpa [beq_iff_eq] using hk
          subst hkeq
          have hfalse : c.holds cfg.sp w e = false := by
            rw [hch_eq, decide_eq_false_iff_not]; exact htag_ne
          exact .branchNo hfalse (ihn s e w now lv hns hnr hxs hpay htg hnow hf hev)
        · simp only [hk, Bool.false_eq_true, ite_false] at hev
          split at hev <;> try simp [WriterPlan.eval] at hev
          rename_i hpy_eq
          have hpy : followWriter cfg false yes s = followWriter cfg false no s := by
            simpa [beq_iff_eq] using hpy_eq
          cases hch : c.holds cfg.sp w e with
          | true => exact .branchYes hch (ihy s e w now lv hns hnr hxs hpay htg hnow hf hev)
          | false => exact .branchNo hch (ihn s e w now lv hns hnr hxs hpay htg hnow hf (hpy ▸ hev))
      | scalar st =>
        dsimp only at hcs hev
        split at hev
        · simp [WriterPlan.eval] at hev
        · split at hev
          · rename_i hsame
            have hpy : followWriter cfg false yes s = followWriter cfg false no s := by
              simpa [beq_iff_eq] using hsame
            cases hch : c.holds cfg.sp w e with
            | true => exact .branchYes hch (ihy s e w now lv hns hnr hxs hpay htg hnow hf hev)
            | false => exact .branchNo hch (ihn s e w now lv hns hnr hxs hpay htg hnow hf (hpy ▸ hev))
          · simp only [WriterPlan.eval] at hev
            cases hch : c.holds cfg.sp w e with
            | true =>
              rw [hcs] at hch; simp [hch] at hev
              exact .branchYes (hcs.trans hch) (ihy s e w now lv hns hnr hxs hpay htg hnow hf hev)
            | false =>
              rw [hcs] at hch; simp [hch] at hev
              exact .branchNo (hcs.trans hch) (ihn s e w now lv hns hnr hxs hpay htg hnow hf hev)

private theorem isOneLit_sound {u : Term} (h : isOneLit u = true) : u = .lit 1 := by
  rcases u with _ | n | _ | _ | _ | _ | _ | _ | _ | _ | _ | _ | _ | _ | _ | _ | _ <;>
    try cases h
  cases n with
  | zero => cases h
  | succ k =>
    cases k with
    | zero => rfl
    | succ _ => cases h

private theorem isSelfPlusOne_sound {limit sp : Nat} {w : Nat → Nat} {e : Env}
    {lv : LiveVals} {s : Frame} {n : Nat}
    (hf : FrameHolds limit sp w e lv s)
    (hrv : ∀ rv', lv.selfRet = some rv' → rv' = BitVec.ofNat 64 n)
    {v : Term} (hplus : isSelfPlusOne s v = true) :
    v.eval sp w e = BitVec.ofNat 64 (n + 1) := by
  have hret_val : ∀ {a : Term}, s.get a = some .selfRet →
      a.eval sp w e = BitVec.ofNat 64 n := by
    intro a ha
    obtain ⟨rv, hrv_some, ha_ev⟩ := Frame.get_sound hf ha
    rw [ha_ev, hrv rv hrv_some]
  cases v <;> try cases hplus
  case add a b =>
    simp only [isSelfPlusOne, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at hplus
    rcases hplus with ⟨h1, hg⟩ | ⟨h1, hg⟩
    · rw [isOneLit_sound h1]
      dsimp only [Term.eval]
      rw [hret_val hg, ← BitVec.ofNat_add]
    · rw [isOneLit_sound h1]
      dsimp only [Term.eval]
      rw [hret_val hg, ← BitVec.ofNat_add, Nat.add_comm]
  case plus a d =>
    simp only [isSelfPlusOne, Bool.and_eq_true, beq_iff_eq] at hplus
    rw [hplus.1]
    dsimp only [Term.eval]
    rw [hret_val hplus.2]
    change BitVec.ofNat 64 n + 1#64 = BitVec.ofNat 64 (n + 1)
    rw [← BitVec.ofNat_add]

set_option maxHeartbeats 1200000 in
private theorem byte_path_sound {cfg : WriterCfg} (hv : cfg.valid = true)
    {limit : Nat} (hlim : limit ≤ 2^cfg.bits)
    {m : HaleMemory.Bytes} {imgSpan : HaleMemory.Span}
    (himg : imgSpan.stop ≤ limit)
    {outPtr dst q childPtr : Nat} {bw off room : W} {ws : List W}
    (hdst_fit : dst + cfg.capacity ≤ limit)
    (hoff_cap : off.toNat + room.toNat ≤ cfg.capacity)
    (hroom_pos : 0 < room.toNat)
    (hbw_lt : bw.toNat < 256)
    (hwrap : FieldAt m imgSpan outPtr cfg.ptrBytes q)
    (htag : FieldAt m imgSpan q 4 cfg.byteTag)
    (hword : FieldAt m imgSpan (q + 4 + 8 * (1 - cfg.tailSlot)) 8 bw.toNat)
    (hchild : FieldAt m imgSpan (q + 4 + 8 * cfg.tailSlot) cfg.ptrBytes childPtr)
    (hchild_lt : childPtr < limit)
    {root : Tree}
    (hrec : ∀ (eChild : Env),
      WriterReady cfg eChild childPtr dst (off + 1#64) (room - 1#64) →
      ExecRec (UnionSpan imgSpan ⟨dst, cfg.capacity⟩)
        (SpanSet ⟨dst + off.toNat, ws.length + 1⟩)
        cfg.selfId cfg.quiet cfg.sp cfg.regs root root eChild 0 (fun _ => 8)
        (heap (HaleMemory.replace m ⟨dst + off.toNat, 1⟩ (fun _ => BitVec.ofNat 8 bw.toNat)))
        (fun rv mm =>
          rv = BitVec.ofNat 64 ws.length ∧
          Agree (UnionSpan imgSpan ⟨dst, cfg.capacity⟩) mm
            (heap (HaleIR.Structural.Output.update m (dst + off.toNat) (bw :: ws)))))
    (t : Tree) :
    ∀ (s : Frame) (e : Env) (w : Nat → Nat) (now : Heap) (lv : LiveVals),
      lv.xs = outPtr → lv.dst = dst → lv.off = off → lv.room = room →
      (s.recursed = true → s.stored = true) →
      (∀ q', lv.payload = some q' → q' = q) →
      (∀ cp', lv.child = some cp' → cp' = childPtr) →
      (∀ tg', lv.tag = some tg' → tg' = cfg.byteTag) →
      (∀ bw', lv.word = some bw' → bw' = bw) →
      (∀ rv', lv.selfRet = some rv' → rv' = BitVec.ofNat 64 ws.length) →
      Agree (UnionSpan imgSpan ⟨dst, cfg.capacity⟩) now
        (heap (if s.recursed then
            HaleIR.Structural.Output.update m (dst + off.toNat) (bw :: ws)
          else if s.stored then
            HaleMemory.replace m ⟨dst + off.toNat, 1⟩ (fun _ => BitVec.ofNat 8 bw.toNat)
          else m)) →
      FrameHolds limit cfg.sp w e lv s →
      (followWriter cfg true t s).eval off room = .emit →
      ws.length + 1 ≤ room.toNat →
      ExecRec (UnionSpan imgSpan ⟨dst, cfg.capacity⟩)
        (SpanSet ⟨dst + off.toNat, ws.length + 1⟩)
        cfg.selfId cfg.quiet cfg.sp cfg.regs root t e s.sites.length w now
        (fun ret last =>
          ret = BitVec.ofNat 64 (ws.length + 1) ∧
          Agree (UnionSpan imgSpan ⟨dst, cfg.capacity⟩) last
            (heap (HaleIR.Structural.Output.update m (dst + off.toNat) (bw :: ws)))) := by
  have hvc := WriterCfg.valid_props hv
  have hcfg : ((cfg.bits = 32 ∧ cfg.ptrBytes = 4) ∨ (cfg.bits = 64 ∧ cfg.ptrBytes = 8)) ∧
      cfg.capacity < 2^31 ∧ cfg.byteTag < 2^32 ∧ cfg.regs.length = 5 ∧ cfg.regs.Nodup ∧
      [cfg.xsSlot, cfg.dstSlot, cfg.offSlot, cfg.roomSlot].Nodup ∧
      (∀ sl ∈ [cfg.xsSlot, cfg.dstSlot, cfg.offSlot, cfg.roomSlot], sl < 4) ∧
      cfg.selfId ≠ cfg.createId ∧ cfg.selfId ≠ cfg.setId ∧ cfg.selfId ≠ cfg.releaseId :=
    ⟨hvc.bits_ptr, hvc.cap_lt, hvc.tag_lt, hvc.regs_len, hvc.regs_nodup,
     hvc.slots_nodup, hvc.slots_lt, hvc.self_ne_create, hvc.self_ne_set, hvc.self_ne_release⟩
  have hbits_le : cfg.bits ≤ 64 ∧ (cfg.ptrBytes = 4 ∨ cfg.ptrBytes = 8) ∧ cfg.bits = 8 * cfg.ptrBytes := by
    rcases hcfg.1 with ⟨h1, h2⟩ | ⟨h1, h2⟩ <;> omega
  have hlim64 : limit ≤ 2^64 :=
    Nat.le_trans hlim (Nat.pow_le_pow_right (by omega) hbits_le.1)
  have hout_lt : outPtr < limit := by
    have := hwrap.1; have hp0 : 0 < cfg.ptrBytes := by rcases hbits_le.2.1 with h | h <;> omega
    simp only [HaleMemory.Span.stop] at himg
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega
  have hq_lt : q < limit := by
    have := htag.1
    simp only [HaleMemory.Span.stop] at himg
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega
  induction t with
  | halt | stuck _ =>
    intro s _ _ _ lv _ _ _ _ _ _ _ _ _ _ _ _ hev _
    simp [followWriter, WriterPlan.eval] at hev
  | ret v =>
    intro s e w now lv _ _ _ _ _ _ _ _ _ hrv hnow hf hev hws_le
    unfold followWriter at hev
    split at hev
    · cases hev
    · split at hev
      · split at hev
        · cases hev
        · split at hev <;> cases hev
        · cases hev
      · split at hev <;> try cases hev
        rename_i hem
        simp only [Bool.and_eq_true] at hem
        obtain ⟨⟨⟨_, hst⟩, hrc⟩, hplus⟩ := hem
        simp only [hrc, hst, ite_true] at hnow
        exact .ret ⟨isSelfPlusOne_sound hf hrv hplus, hnow⟩
  | step ev rest ih =>
    intro s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le
    unfold followWriter at hev
    cases hstep : stepFrame cfg true s ev with
    | none => rw [hstep] at hev; cases hev
    | some pair =>
      rw [hstep] at hev
      rcases pair with ⟨cell, u⟩
      dsimp only at hev
      cases stepFrame_inv hstep with
      | @loadWrapper a hpa hns hnr =>
        simp only [hnr, hns, Bool.false_eq_true, ite_false] at hnow
        obtain ⟨p, hp_which, _, hp_ev⟩ :=
          ptrAddr_sound hv hlim hf (hxs ▸ hout_lt) hpa (Or.inl rfl)
        have hp_eq : p = outPtr := by
          rcases hp_which with ⟨_, h⟩ | ⟨h, _⟩; exact h.trans hxs; cases h
        subst hp_eq
        have ha_ev : a.eval cfg.sp w e = BitVec.ofNat 64 p := by
          simpa using hp_ev (by simpa using hout_lt)
        have hcov := covers_union_left (dstSpan := ⟨dst, cfg.capacity⟩) hwrap.1
          (by simp only [HaleMemory.Span.stop] at himg ⊢; omega)
        rw [← ha_ev] at hcov
        refine .load hcov ?_
        have hload_val : now.load (a.eval cfg.sp w e) cfg.ptrBytes = BitVec.ofNat 64 q := by
          rw [hnow.load hcov, ha_ev, heap_load_at m (by
            have := hwrap.1; simp only [HaleMemory.Span.stop] at himg
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega),
            hwrap.2]
        rw [hload_val]
        let lv' := { lv with payload := some q }
        have hq_mask : BitVec.ofNat 64 q &&& mask cfg.ptrBytes = BitVec.ofNat 64 q :=
          mask_of_lt_ptr hbits_le.2.1 (by rw [← hbits_le.2.2]; exact Nat.lt_of_lt_of_le hq_lt hlim)
        have hf' := frameHolds_step_load (lv' := lv') hf
          ⟨rfl, rfl, rfl, rfl, rfl, rfl,
            fun q' hq' => congrArg some (hpay q' hq').symm,
            fun _ h => h, fun _ h => h, fun _ h => h⟩
          cfg.ptrBytes (BitVec.ofNat 64 q) .payload
          ⟨q, rfl, hq_lt, hq_mask⟩ ⟨q, rfl, hq_lt, rfl⟩
        exact execRec_push_site (ih { s with loaded := true, sites := s.sites ++ [some .payload] }
          _ _ now lv' hxs hdst hoff hroom hrs_imp
          (fun _ h => (Option.some.inj h).symm) hcp htg hwd hrv
          (by simpa [hnr, hns] using hnow) hf' hev hws_le)
      | @loadTag a hpa hns hnr =>
        simp only [hnr, hns, Bool.false_eq_true, ite_false] at hnow
        obtain ⟨p, hp_which, _, hp_ev⟩ :=
          ptrAddr_sound hv hlim hf (hxs ▸ hout_lt) hpa (Or.inr rfl)
        have hp_eq : p = q := by
          rcases hp_which with ⟨h, _⟩ | ⟨_, h⟩; cases h; exact hpay p h
        subst hp_eq
        have ha_ev : a.eval cfg.sp w e = BitVec.ofNat 64 p := by
          simpa using hp_ev (by simpa using hq_lt)
        have hcov := covers_union_left (dstSpan := ⟨dst, cfg.capacity⟩) htag.1
          (by simp only [HaleMemory.Span.stop] at himg ⊢; omega)
        rw [← ha_ev] at hcov
        refine .load hcov ?_
        have hload_val : now.load (a.eval cfg.sp w e) 4 = BitVec.ofNat 64 cfg.byteTag := by
          rw [hnow.load hcov, ha_ev, heap_load_at m (by
            have := htag.1; simp only [HaleMemory.Span.stop] at himg
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega),
            htag.2]
        rw [hload_val]
        let lv' := { lv with tag := some cfg.byteTag }
        have ht_mask : BitVec.ofNat 64 cfg.byteTag &&& mask 4 = BitVec.ofNat 64 cfg.byteTag :=
          mask_of_lt_ptr (Or.inl rfl) hcfg.2.2.1
        have hf' := frameHolds_step_load (lv' := lv') hf
          ⟨rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h, fun _ h => h,
            fun tg' htg' => congrArg some (htg tg' htg').symm, fun _ h => h⟩
          4 (BitVec.ofNat 64 cfg.byteTag) .tag
          ⟨cfg.byteTag, rfl, hcfg.2.2.1, ht_mask⟩ ⟨cfg.byteTag, rfl, hcfg.2.2.1, rfl⟩
        exact execRec_push_site (ih { s with loaded := true, sites := s.sites ++ [some .tag] }
          _ _ now lv' hxs hdst hoff hroom hrs_imp
          hpay hcp (fun _ h => (Option.some.inj h).symm) hwd hrv
          (by simpa [hnr, hns] using hnow) hf' hev hws_le)
      | @loadChild a _ hns hnr hpa =>
        simp only [hnr, hns, Bool.false_eq_true, ite_false] at hnow
        obtain ⟨p, hp_which, _, hp_ev⟩ :=
          ptrAddr_sound hv hlim hf (hxs ▸ hout_lt) hpa (Or.inr rfl)
        have hp_eq : p = q := by
          rcases hp_which with ⟨h, _⟩ | ⟨_, h⟩; cases h; exact hpay p h
        subst hp_eq
        have hpd_lt : p + (4 + 8 * cfg.tailSlot) < limit := by
          have := hchild.1; have hp0 : 0 < cfg.ptrBytes := by rcases hbits_le.2.1 with h | h <;> omega
          simp only [HaleMemory.Span.stop] at himg
          simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega
        have ha_ev : a.eval cfg.sp w e = BitVec.ofNat 64 (p + 4 + 8 * cfg.tailSlot) := by
          rw [hp_ev hpd_lt]; congr 1; omega
        have hcov := covers_union_left (dstSpan := ⟨dst, cfg.capacity⟩) hchild.1
          (by simp only [HaleMemory.Span.stop] at himg ⊢; omega)
        rw [← ha_ev] at hcov
        refine .load hcov ?_
        have hload_val : now.load (a.eval cfg.sp w e) cfg.ptrBytes = BitVec.ofNat 64 childPtr := by
          rw [hnow.load hcov, ha_ev, heap_load_at m (by
            have := hchild.1; simp only [HaleMemory.Span.stop] at himg
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega),
            hchild.2]
        rw [hload_val]
        let lv' := { lv with child := some childPtr }
        have hc_mask : BitVec.ofNat 64 childPtr &&& mask cfg.ptrBytes = BitVec.ofNat 64 childPtr :=
          mask_of_lt_ptr hbits_le.2.1 (by rw [← hbits_le.2.2]; exact Nat.lt_of_lt_of_le hchild_lt hlim)
        have hf' := frameHolds_step_load (lv' := lv') hf
          ⟨rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h,
            fun cp' hcp' => congrArg some (hcp cp' hcp').symm,
            fun _ h => h, fun _ h => h⟩
          cfg.ptrBytes (BitVec.ofNat 64 childPtr) .child
          ⟨childPtr, rfl, hchild_lt, hc_mask⟩ ⟨childPtr, rfl, hchild_lt, rfl⟩
        exact execRec_push_site (ih { s with loaded := true, sites := s.sites ++ [some .child] }
          _ _ now lv' hxs hdst hoff hroom hrs_imp
          hpay (fun _ h => (Option.some.inj h).symm) htg hwd hrv
          (by simpa [hnr, hns] using hnow) hf' hev hws_le)
      | @loadWord a k _ hns hnr hpa hk_or =>
        simp only [hnr, hns, Bool.false_eq_true, ite_false] at hnow
        obtain ⟨p, hp_which, _, hp_ev⟩ :=
          ptrAddr_sound hv hlim hf (hxs ▸ hout_lt) hpa (Or.inr rfl)
        have hp_eq : p = q := by
          rcases hp_which with ⟨h, _⟩ | ⟨_, h⟩; cases h; exact hpay p h
        subst hp_eq
        have hpd_lt : p + (4 + 8 * (1 - cfg.tailSlot)) < limit := by
          have := hword.1; simp only [HaleMemory.Span.stop] at himg
          simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega
        have ha_ev : a.eval cfg.sp w e = BitVec.ofNat 64 (p + 4 + 8 * (1 - cfg.tailSlot)) := by
          rw [hp_ev hpd_lt]; congr 1; omega
        let lv' := { lv with word := some bw }
        rcases hk_or with rfl | rfl
        · have hcov := covers_union_left (dstSpan := ⟨dst, cfg.capacity⟩) hword.1
            (by simp only [HaleMemory.Span.stop] at himg ⊢; omega)
          rw [← ha_ev] at hcov
          refine .load hcov ?_
          have hload_val : now.load (a.eval cfg.sp w e) 8 = bw := by
            rw [hnow.load hcov, ha_ev, heap_load_at m (by
              have := hword.1; simp only [HaleMemory.Span.stop] at himg
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega),
              hword.2, BitVec.ofNat_toNat, BitVec.setWidth_eq]
          rw [hload_val]
          have hbw_mask : bw &&& mask 8 = bw := by
            rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]
          have hf' := frameHolds_step_load (lv' := lv') hf
            ⟨rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h, fun _ h => h, fun _ h => h,
              fun bw' hbw' => congrArg some (hwd bw' hbw').symm⟩
            8 bw .byteWord
            ⟨bw, rfl, by rw [hbw_mask], Or.inl hbw_mask⟩ ⟨bw, rfl, rfl, Or.inl rfl⟩
          exact execRec_push_site (ih { s with loaded := true, sites := s.sites ++ [some .byteWord] }
            _ _ now lv' hxs hdst hoff hroom hrs_imp
            hpay hcp htg (fun _ h => (Option.some.inj h).symm) hrv
            (by simpa [hnr, hns] using hnow) hf' hev hws_le)
        · have hlow := hword.low_byte
          have hcov := covers_union_left (dstSpan := ⟨dst, cfg.capacity⟩) hlow.1
            (by simp only [HaleMemory.Span.stop] at himg ⊢; omega)
          rw [← ha_ev] at hcov
          refine .load hcov ?_
          have hload_val : now.load (a.eval cfg.sp w e) 1 = BitVec.ofNat 64 (bw.toNat % 256) := by
            rw [hnow.load hcov, ha_ev, heap_load_at m (by
              have := hlow.1; simp only [HaleMemory.Span.stop] at himg
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at this; omega),
              hlow.2]
          rw [hload_val]
          have hb1_eq : BitVec.ofNat 64 (bw.toNat % 256) &&& 255#64 = bw &&& 255#64 := by
            apply BitVec.eq_of_toNat_eq
            simp only [BitVec.toNat_and, BitVec.toNat_ofNat, show 255 % 2^64 = 2^8 - 1 by decide]
            rw [Nat.and_two_pow_sub_one_eq_mod, Nat.and_two_pow_sub_one_eq_mod,
              Nat.mod_eq_of_lt (show bw.toNat % 256 < 2^64 by omega),
              Nat.mod_mod]
          have hb1_mask : BitVec.ofNat 64 (bw.toNat % 256) &&& mask 1 = BitVec.ofNat 64 (bw.toNat % 256) := by
            apply BitVec.eq_of_toNat_eq
            rw [show mask 1 = 255#64 by decide]
            simp only [BitVec.toNat_and, BitVec.toNat_ofNat, show 255 % 2^64 = 2^8 - 1 by decide]
            rw [Nat.and_two_pow_sub_one_eq_mod,
              Nat.mod_eq_of_lt (show bw.toNat % 256 < 2^64 by omega), Nat.mod_mod]
          have hf' := frameHolds_step_load (lv' := lv') hf
            ⟨rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h, fun _ h => h, fun _ h => h,
              fun bw' hbw' => congrArg some (hwd bw' hbw').symm⟩
            1 (BitVec.ofNat 64 (bw.toNat % 256)) .byteWord
            ⟨bw, rfl, by rw [hb1_mask]; exact hb1_eq, Or.inr hb1_mask⟩
            ⟨bw, rfl, hb1_eq, Or.inr rfl⟩
          exact execRec_push_site (ih { s with loaded := true, sites := s.sites ++ [some .byteWord] }
            _ _ now lv' hxs hdst hoff hroom hrs_imp
            hpay hcp htg (fun _ h => (Option.some.inj h).symm) hrv
            (by simpa [hnr, hns] using hnow) hf' hev hws_le)
      | @storeByte a v _ hns hnr hdst_off hbyte_val =>
        simp only [hnr, hns, Bool.false_eq_true, ite_false] at hnow
        have ha_ev : a.eval cfg.sp w e = BitVec.ofNat 64 (dst + off.toNat) := by
          have := isDstAtOff_sound hv hlim hf (by rw [hdst, hoff]; omega)
            (by rw [hoff]; omega) hdst_off
          rwa [hdst, hoff] at this
        have hcovW : Covers (SpanSet ⟨dst + off.toNat, ws.length + 1⟩) (a.eval cfg.sp w e) 1 := by
          rw [ha_ev]
          exact covers_span_one
            (by simp [HaleMemory.Span.contains, HaleMemory.Span.stop])
            (by simp [HaleMemory.Span.stop]; omega)
        obtain ⟨bw', hbw_some, hbw_low, _⟩ := isByteVal_sound hf hbyte_val
        have hbw_eq := hwd bw' hbw_some; subst bw'
        have hv_oct : BitVec.ofNat 8 (v.eval cfg.sp w e).toNat = BitVec.ofNat 8 bw.toNat := by
          apply BitVec.eq_of_toNat_eq
          have h1 := congrArg BitVec.toNat hbw_low
          simp only [BitVec.toNat_and, BitVec.toNat_ofNat, show 255 % 2^64 = 2^8 - 1 by decide,
            Nat.and_two_pow_sub_one_eq_mod] at h1 ⊢
          exact h1
        refine .store hcovW ?_
        have hstore_agree : Agree (UnionSpan imgSpan ⟨dst, cfg.capacity⟩)
            (now.store (a.eval cfg.sp w e) 1 (v.eval cfg.sp w e))
            (heap (HaleMemory.replace m ⟨dst + off.toNat, 1⟩ (fun _ => BitVec.ofNat 8 bw.toNat))) := by
          have h1 := hnow.store (a.eval cfg.sp w e) 1 (v.eval cfg.sp w e)
          have hhs : (heap m).store (a.eval cfg.sp w e) 1 (v.eval cfg.sp w e) =
              heap (HaleMemory.replace m ⟨dst + off.toNat, 1⟩ (fun _ => BitVec.ofNat 8 bw.toNat)) := by
            rw [ha_ev, heap_store_one m (by omega)]
            congr 1; congr 1; funext _; exact hv_oct
          rwa [hhs] at h1
        have hf' := frameHolds_step_none hf
        exact execRec_push_site (ih { s with stored := true, sites := s.sites ++ [none] } _ _ _ lv hxs hdst hoff hroom
          (fun _ => rfl) hpay hcp htg hwd hrv
          (by simpa [hnr] using hstore_agree)
          ⟨hf'.1, hf'.2.1, hf.2.2⟩ hev hws_le)
      | callCreate _ _ _ _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hcfg.2.2.2.2.2.2.2.1) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [(s.sites.length, false)] x (some (.scratch s.sites.length))
          ⟨Nat.lt_succ_self _, rfl⟩
        exact execRec_push_site (ih { s with scopes := [(s.sites.length, false)], sites := s.sites ++ [some (.scratch s.sites.length)] }
          _ _ m' lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv
          (same.trans hnow) hf' hev hws_le)
      | @callSet _ sc _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hcfg.2.2.2.2.2.2.2.2.1) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [(sc, true)] x none trivial
        exact execRec_push_site (ih { s with scopes := [(sc, true)], sites := s.sites ++ [none] }
          _ _ m' lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv
          (same.trans hnow) hf' hev hws_le)
      | callRelease _ _ =>
        refine .quietCall (by simp [WriterCfg.quiet]) (Ne.symm hcfg.2.2.2.2.2.2.2.2.2) (fun x m' same => ?_)
        have hf' := frameHolds_step_quiet hf [] x none trivial
        exact execRec_push_site (ih { s with scopes := [], sites := s.sites ++ [none] }
          _ _ m' lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv
          (same.trans hnow) hf' hev hws_le)
      | @callSelf args offNext roomPrev _ hst hnr hlen5 _ hg_child hg_dst hre_off hre_room hon hrp =>
        simp only [hnr, hst, Bool.false_eq_true, ite_false, ite_true] at hnow
        let R := UnionSpan imgSpan ⟨dst, cfg.capacity⟩
        let m2 := HaleIR.Structural.Output.update m (dst + off.toNat) (bw :: ws)
        refine .selfCall
          (mid := fun rv mm => rv = BitVec.ofNat 64 ws.length ∧ Agree R mm (heap m2))
          (by rw [hlen5, hcfg.2.2.2.1])
          (fun eChild hplaced => ?_)
          (fun retVal mMid ⟨hrv_eq, hmid_agree⟩ => ?_)
        · have hxs_idx : 1 + cfg.xsSlot < 5 := by
            have := hcfg.2.2.2.2.2.2.1 cfg.xsSlot (by simp); omega
          have hdst_idx : 1 + cfg.dstSlot < 5 := by
            have := hcfg.2.2.2.2.2.2.1 cfg.dstSlot (by simp); omega
          have hoff_idx : 1 + cfg.offSlot < 5 := by
            have := hcfg.2.2.2.2.2.2.1 cfg.offSlot (by simp); omega
          have hroom_idx : 1 + cfg.roomSlot < 5 := by
            have := hcfg.2.2.2.2.2.2.1 cfg.roomSlot (by simp); omega
          have argAt : ∀ k (hk : k < 5),
              eChild.reg cfg.regs[k]! = (args[k]!).eval cfg.sp w e := by
            intro k hk
            have hkr : k < cfg.regs.length := by rw [hcfg.2.2.2.1]; exact hk
            have hka : k < (args.map (Term.eval cfg.sp w e)).length := by
              simp [hlen5, hk]
            have hp := hplaced.2 k hkr hka
            rw [getElem!_pos cfg.regs k hkr, hp, List.getElem_map,
              getElem!_pos args k (by rw [hlen5]; exact hk)]
          have hchild_ev : (args[1 + cfg.xsSlot]!).eval cfg.sp w e = BitVec.ofNat 64 childPtr := by
            obtain ⟨cp', hcp_some, _, hcp_ev⟩ := Frame.get_sound hf hg_child
            rw [hcp_ev, hcp cp' hcp_some]
          have hdst_ev : (args[1 + cfg.dstSlot]!).eval cfg.sp w e = BitVec.ofNat 64 dst := by
            have hch := Frame.get_sound hf hg_dst
            simp only [CellHolds] at hch
            rwa [hdst] at hch
          have hoff_ev : (args[1 + cfg.offSlot]!).eval cfg.sp w e = off + 1#64 := by
            rw [reifyScalar_sound hf hre_off, hoff]
            cases offNext <;> simp [isOffNext] at hon
            rename_i a b
            rcases hon with ⟨ha, hb⟩ | ⟨ha, hb⟩
            · cases a <;> simp [ScalarExpr.isOff] at ha
              cases b <;> simp [ScalarExpr.isLit] at hb
              subst hb; rfl
            · cases a <;> simp [ScalarExpr.isLit] at ha
              cases b <;> simp [ScalarExpr.isOff] at hb
              subst ha; simp [ScalarExpr.eval, BitVec.add_comm]
          have hroom_ev : (args[1 + cfg.roomSlot]!).eval cfg.sp w e = room - 1#64 := by
            rw [reifyScalar_sound hf hre_room, hroom]
            cases roomPrev <;> simp [isRoomPrev] at hrp
            · rename_i a b
              rcases hrp with ⟨ha, hb⟩ | ⟨ha, hb⟩
              · cases a <;> simp [ScalarExpr.isRoom] at ha
                cases b <;> simp [ScalarExpr.isLit] at hb
                subst hb
                simp only [ScalarExpr.eval]
                have : BitVec.ofNat 64 18446744073709551615 = -1#64 := by decide
                rw [this, ← BitVec.sub_eq_add_neg]
              · cases a <;> simp [ScalarExpr.isLit] at ha
                cases b <;> simp [ScalarExpr.isRoom] at hb
                subst ha
                simp only [ScalarExpr.eval]
                have : BitVec.ofNat 64 18446744073709551615 = -1#64 := by decide
                rw [this, BitVec.add_comm, ← BitVec.sub_eq_add_neg]
            · rename_i a b
              obtain ⟨ha, hb⟩ := hrp
              cases a <;> simp [ScalarExpr.isRoom] at ha
              cases b <;> simp [ScalarExpr.isLit] at hb
              subst hb; rfl
          have hready_child : WriterReady cfg eChild childPtr dst (off + 1#64) (room - 1#64) :=
            ⟨(argAt _ hxs_idx).trans hchild_ev,
             (argAt _ hdst_idx).trans hdst_ev,
             (argAt _ hoff_idx).trans hoff_ev,
             (argAt _ hroom_idx).trans hroom_ev⟩
          exact (ExecRec.congr hnow (hrec eChild hready_child)).mono
            (fun rv mm₁ ⟨mm₂, hsame, hrv_eq, hm2⟩ => ⟨hrv_eq, hsame.trans hm2⟩)
        · subst hrv_eq
          let rv0 := BitVec.ofNat 64 ws.length
          let lv' := { lv with selfRet := some rv0 }
          have hf' : FrameHolds limit cfg.sp
              (fun j => if j = s.sites.length then 8 else w j)
              (stepEnv e s.sites.length rv0) lv'
              { s with recursed := true, sites := s.sites ++ [some .selfRet] } := by
            have liftCell : ∀ {v : W} {cell : Cell},
                (∀ sc, cell = .scratch sc → sc ≠ s.sites.length) →
                CellHolds limit cfg.sp w e lv s.sites.length v cell →
                CellHolds limit cfg.sp (fun j => if j = s.sites.length then 8 else w j)
                  (stepEnv e s.sites.length rv0) lv' (s.sites.length + 1) v cell := by
              intro v cell hneq hch
              cases cell <;> simp only [CellHolds, lv'] at hch ⊢
              case scratch sc =>
                have hne := hneq sc rfl
                exact ⟨by omega, by simp [stepEnv, hne, hch.2]⟩
              case selfRet =>
                obtain ⟨rv', hrv_some, hv_eq⟩ := hch
                exact ⟨rv0, rfl, hv_eq.trans (hrv rv' hrv_some)⟩
              all_goals exact hch
            refine ⟨?_, ?_, hf.2.2⟩
            · intro r cell hr
              have hch := hf.1 r cell hr
              simp only [List.length_append, List.length_singleton]
              refine liftCell ?_ hch
              intro sc hsc; subst hsc; simp only [CellHolds] at hch; omega
            · intro i cell hi
              simp only [List.length_append, List.length_singleton]
              rw [List.getElem?_append] at hi
              split at hi
              · rename_i hlt
                have ⟨hc1, hc2⟩ := hf.2.1 i cell hi
                have hne : i ≠ s.sites.length := by omega
                simp only [stepEnv, hne, ite_false]
                have hsc_ne : ∀ sc, cell = .scratch sc → sc ≠ s.sites.length := by
                  intro sc hsc; subst hsc; simp only [CellHolds] at hc1; omega
                exact ⟨liftCell hsc_ne hc1, liftCell hsc_ne hc2⟩
              · rename_i hge
                cases hd_sub : i - s.sites.length with
                | succ d => rw [hd_sub] at hi; simp at hi
                | zero =>
                  have hieq : i = s.sites.length := by omega
                  subst hieq
                  simp only [Nat.sub_self, List.getElem?_cons_zero, Option.some.injEq] at hi
                  subst hi
                  have hmask8 : rv0 &&& mask 8 = rv0 := by
                    rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]
                  have hite_w : (if s.sites.length = s.sites.length then 8 else w s.sites.length) = 8 := by simp
                  have hite_e : (if s.sites.length = s.sites.length then rv0 else e.oracle s.sites.length) = rv0 := by simp
                  dsimp only [stepEnv, CellHolds, lv']
                  rw [hite_e, hite_w, hmask8]
                  exact ⟨⟨rv0, rfl, rfl⟩, ⟨rv0, rfl, rfl⟩⟩
          exact execRec_push_site (ih { s with recursed := true, sites := s.sites ++ [some .selfRet] } _ _ mMid lv'
            hxs hdst hoff hroom (fun _ => hst)
            hpay hcp htg hwd (fun _ h => (Option.some.inj h).symm)
            hmid_agree hf' hev hws_le)
  | branch c yes no ihy ihn =>
    intro s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le
    unfold followWriter at hev
    cases hcl : classifyTest s c with
    | none => rw [hcl] at hev; simp [WriterPlan.eval] at hev
    | some bk =>
      rw [hcl] at hev
      have hcs := classifyTest_sound hf hcl
      cases bk with
      | tagEq k =>
        obtain ⟨_, tg, htg_some, _, hch_eq⟩ := hcs
        have htg_eq := htg tg htg_some
        subst htg_eq
        dsimp only at hev
        by_cases hk : k == cfg.byteTag
        · simp only [hk, ite_true] at hev
          have hkeq : k = cfg.byteTag := by simpa [beq_iff_eq] using hk
          subst hkeq
          have htrue : c.holds cfg.sp w e = true := by
            rw [hch_eq]; simp
          exact .branchYes htrue
            (ihy s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le)
        · simp only [hk, Bool.false_eq_true, ite_false] at hev
          have hkne : cfg.byteTag ≠ k := by
            intro heq; subst heq; simp at hk
          have hfalse : c.holds cfg.sp w e = false := by
            rw [hch_eq, decide_eq_false_iff_not]; exact hkne
          exact .branchNo hfalse
            (ihn s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le)
      | byteGt255 =>
        obtain ⟨bw', hbw_some, hfalse_fn⟩ := hcs
        have hbw_eq := hwd bw' hbw_some
        subst hbw_eq
        dsimp only at hev
        exact .branchNo (hfalse_fn hbw_lt)
          (ihn s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le)
      | byteLt256 =>
        obtain ⟨bw', hbw_some, htrue_fn⟩ := hcs
        have hbw_eq := hwd bw' hbw_some
        subst hbw_eq
        dsimp only at hev
        exact .branchYes (htrue_fn hbw_lt)
          (ihy s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le)
      | scalar st =>
        dsimp only at hcs hev
        rw [hoff, hroom] at hcs
        split at hev
        · simp [WriterPlan.eval] at hev
        · split at hev
          · rename_i hsame
            have hpy : followWriter cfg true yes s = followWriter cfg true no s := by
              simpa [beq_iff_eq] using hsame
            cases hch : c.holds cfg.sp w e with
            | true =>
              exact .branchYes hch
                (ihy s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le)
            | false =>
              exact .branchNo hch
                (ihn s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf (hpy ▸ hev) hws_le)
          · simp only [WriterPlan.eval] at hev
            cases hch : st.holds off room with
            | true =>
              simp only [hch, ite_true] at hev
              exact .branchYes (hcs.trans hch)
                (ihy s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le)
            | false =>
              simp only [hch, Bool.false_eq_true, ite_false] at hev
              exact .branchNo (hcs.trans hch)
                (ihn s e w now lv hxs hdst hoff hroom hrs_imp hpay hcp htg hwd hrv hnow hf hev hws_le)

private theorem initialFrame_holds {cfg : WriterCfg} {limit : Nat} {e : Env}
    {outPtr dst : Nat} {off room : W}
    (hready : WriterReady cfg e outPtr dst off room) :
    FrameHolds limit cfg.sp (fun _ => 8) e
      { arena := e.reg cfg.regs[0]!, xs := outPtr, dst := dst, off := off, room := room }
      (initialFrame cfg) := by
  refine ⟨?_, ?_, fun _ => ⟨rfl, rfl, rfl, rfl⟩⟩
  · intro r c hlook
    simp only [initialFrame, List.lookup] at hlook
    split at hlook
    · rename_i heq
      injection hlook with hc; subst hc
      have hr : r = cfg.regs[0]! := by simpa [beq_iff_eq] using heq
      subst hr; rfl
    · split at hlook
      · rename_i heq
        injection hlook with hc; subst hc
        have hr : r = cfg.regs[1 + cfg.xsSlot]! := by simpa [beq_iff_eq] using heq
        subst hr; exact hready.1
      · split at hlook
        · rename_i heq
          injection hlook with hc; subst hc
          have hr : r = cfg.regs[1 + cfg.dstSlot]! := by simpa [beq_iff_eq] using heq
          subst hr; exact hready.2.1
        · split at hlook
          · rename_i heq
            injection hlook with hc; subst hc
            have hr : r = cfg.regs[1 + cfg.offSlot]! := by simpa [beq_iff_eq] using heq
            subst hr; exact hready.2.2.1
          · split at hlook
            · rename_i heq
              injection hlook with hc; subst hc
              have hr : r = cfg.regs[1 + cfg.roomSlot]! := by simpa [beq_iff_eq] using heq
              subst hr; exact hready.2.2.2
            · cases hlook
  · intro i c hi
    unfold initialFrame at hi
    cases i <;> simp at hi

/-- Turn any verified symbolic `WriterPlan` pair on `root : Tree` into a
    target-neutral `LinkedWriter` over `cfg.bits` and `cfg.ptrBytes`. -/
def linkedWriterOfTree (cfg : WriterCfg) (limit : Nat) (root : Tree)
    (pt pb : WriterPlan) {A : Type} (v : HaleIR.Structural.Output.View A)
    (image : A → Image)
    (hstream : StreamImage v image cfg.byteTag cfg.tailSlot)
    (hlim : limit ≤ 2^cfg.bits)
    (hread : readWriterTree cfg root = some (pt, pb))
    (hplans : ValidPlans cfg.capacity pt pb) :
    LinkedWriter cfg.bits cfg.ptrBytes cfg.capacity v image := by
  have hread_unpack : cfg.valid = true ∧
      followWriter cfg false root (initialFrame cfg) = pt ∧
      followWriter cfg true root (initialFrame cfg) = pb := by
    unfold readWriterTree at hread
    simp only [guard, Option.bind_eq_bind] at hread
    split at hread <;> try simp [failure] at hread
    rename_i hv
    split at hread <;> try simp at hread
    exact ⟨hv, hread⟩
  obtain ⟨hv, hpt, hpb⟩ := hread_unpack
  have hvc := WriterCfg.valid_props hv
  have hcap_bounds : 0 < cfg.capacity ∧ cfg.capacity < 2^31 ∧
      (cfg.ptrBytes = 4 ∨ cfg.ptrBytes = 8) := by
    refine ⟨hvc.cap_pos, hvc.cap_lt, ?_⟩
    rcases hvc.bits_ptr with ⟨_, h⟩ | ⟨_, h⟩
    · exact Or.inl h
    · exact Or.inr h
  have hptr_pos : 0 < cfg.ptrBytes := by rcases hcap_bounds.2.2 with h | h <;> omega
  refine {
    Ctx := Env
    limit := limit
    limitBound := hlim
    capacityPos := hcap_bounds.1
    byteTag := cfg.byteTag
    tailSlot := cfg.tailSlot
    stream := hstream
    Ready := WriterReady cfg
    Exec := fun ctx R Wset m post =>
      ExecRec R Wset cfg.selfId cfg.quiet cfg.sp cfg.regs root root ctx 0 (fun _ => 8) m post
    mono := fun h got => got.mono h
    frame := fun hsub got => got.frame hsub
    writeValid := ?_
    refuseInvalid := ?_
  }
  · intro ctx m imgSpan fuel outPtr dst off room x hctx himg hdst hdisj hstored hexact hcap hbound
    induction fuel generalizing ctx m outPtr off room x with
    | zero =>
      rcases hstream.classify x with ⟨_, _, _, _, _, _, heq⟩ | ⟨_, _, _, _, _, heq⟩ <;>
        (rw [heq] at hstored; cases hstored)
    | succ fuel ih =>
      have hp_valid := hplans off room
      simp only [hcap, ite_true] at hp_valid
      obtain ⟨hpt_ev, hpb_ev⟩ := hp_valid
      rw [← hpt] at hpt_ev
      rw [← hpb] at hpb_ev
      let lv0 : LiveVals := {
        arena := ctx.reg cfg.regs[0]!
        xs := outPtr
        dst := dst
        off := off
        room := room
      }
      have hf0 : FrameHolds limit cfg.sp (fun _ => 8) ctx lv0 (initialFrame cfg) :=
        initialFrame_holds hctx
      rcases hstream.classify x with
        ⟨hwords_nil, _, tg, fs, htg_ne, htg_lt, himg_eq⟩ |
        ⟨bw, rest, hwords_cons, _, hspan_succ, himg_eq⟩
      · have hspan0 : v.span x = 0 := by
          have := v.length x; rw [hwords_nil] at this; exact this.symm
        rw [himg_eq] at hstored
        cases hstored with
        | node hwrap htag _ =>
          have hexec := terminal_path_sound hv hlim himg hwrap htag htg_ne htg_lt
            (dstSpan := ⟨dst, cfg.capacity⟩)
            (Wset := SpanSet ⟨dst + off.toNat, v.span x⟩)
            (root := root) root (initialFrame cfg) ctx (fun _ => 8) (heap m) lv0
            rfl rfl rfl (fun _ h => by cases h) (fun _ h => by cases h)
            (Agree.refl (heap m)) hf0 hpt_ev
          refine hexec.mono ?_
          intro ret last ⟨hret, hlast⟩
          rw [hspan0, hwords_nil, update_nil]
          exact ⟨hret, fun a ha => hlast a ha⟩
      · have hroom_pos : 0 < room.toNat := by omega
        have hroom_ne0 : (room == 0#64) = false := by
          rw [beq_eq_false_iff_ne]
          intro heq; subst heq; simp at hroom_pos
        rw [hroom_ne0] at hpb_ev
        simp only [Bool.false_eq_true, ite_false] at hpb_ev
        rw [hwords_cons] at hexact
        have hbw_lt : bw.toNat < 256 := HaleIR.Structural.Output.headExact hexact
        have hexact_rest : HaleIR.Structural.Output.Exact (v.words rest) :=
          HaleIR.Structural.Output.tailExact hexact
        rw [himg_eq] at hstored
        cases hstored with
        | @node _ _ q _ _ hwrap htag hchildren =>
          have htail_le : cfg.tailSlot ≤ 1 := hstream.tailOk
          have hword_mem : (byteFields cfg.tailSlot bw (image rest))[1 - cfg.tailSlot]? =
              some (.word bw) := by
            have h01 : cfg.tailSlot = 0 ∨ cfg.tailSlot = 1 := by omega
            rcases h01 with h0 | h1
            · simp [byteFields, h0]
            · simp [byteFields, h1]
          have hchild_mem : (byteFields cfg.tailSlot bw (image rest))[cfg.tailSlot]? =
              some (.ref (image rest)) := by
            have h01 : cfg.tailSlot = 0 ∨ cfg.tailSlot = 1 := by omega
            rcases h01 with h0 | h1
            · simp [byteFields, h0]
            · simp [byteFields, h1]
          have hword_stored := hchildren (1 - cfg.tailSlot) (.word bw) hword_mem
          have hchild_stored := hchildren cfg.tailSlot (.ref (image rest)) hchild_mem
          have hword : FieldAt m imgSpan (q + 4 + 8 * (1 - cfg.tailSlot)) 8 bw.toNat := by
            cases hword_stored with | word hf => exact hf
          rcases hchild_stored with _ | @⟨_, _, _, childPtr, hchild, hrest_stored⟩
          have hchild_lt : childPtr < limit := hrest_stored.ptr_lt hptr_pos himg
          have hlen_rest : (v.words rest).length = v.span rest := v.length rest
          have hws_le : (v.words rest).length + 1 ≤ room.toNat := by omega
          let m1 := HaleMemory.replace m ⟨dst + off.toNat, 1⟩ (fun _ => BitVec.ofNat 8 bw.toNat)
          have hm1_img : ∀ p, imgSpan.contains p → m1 p = m p := by
            intro p hp
            have hnot : ¬ (HaleMemory.Span.mk (dst + off.toNat) 1).contains p := by
              intro hc
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hdisj
              simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hp hc
              omega
            exact HaleMemory.outside hnot _ _
          have hrest_m1 : StoredImage cfg.ptrBytes m1 imgSpan fuel (image rest) childPtr :=
            hrest_stored.congr (fun p hp => (hm1_img p hp).symm)
          have hoff1_nat : (off + 1#64).toNat = off.toNat + 1 := by
            have := hcap_bounds.2.1
            rw [BitVec.toNat_add, BitVec.toNat_ofNat,
              Nat.mod_eq_of_lt (show 1 < 2^64 by decide),
              Nat.mod_eq_of_lt (by omega)]
          have hroom1_nat : (room - 1#64).toNat = room.toNat - 1 := by
            have := room.isLt
            simp only [BitVec.toNat_sub, BitVec.toNat_ofNat]
            omega
          have hrec_fn : ∀ (eChild : Env),
              WriterReady cfg eChild childPtr dst (off + 1#64) (room - 1#64) →
              ExecRec (UnionSpan imgSpan ⟨dst, cfg.capacity⟩)
                (SpanSet ⟨dst + off.toNat, (v.words rest).length + 1⟩)
                cfg.selfId cfg.quiet cfg.sp cfg.regs root root eChild 0 (fun _ => 8) (heap m1)
                (fun rv mm =>
                  rv = BitVec.ofNat 64 (v.words rest).length ∧
                  Agree (UnionSpan imgSpan ⟨dst, cfg.capacity⟩) mm
                    (heap (HaleIR.Structural.Output.update m (dst + off.toNat)
                      (bw :: v.words rest)))) := by
            intro eChild hready_child
            have hcap_child : (off + 1#64).toNat + (room - 1#64).toNat ≤ cfg.capacity := by
              rw [hoff1_nat, hroom1_nat]; omega
            have hbound_child : v.span rest ≤ (room - 1#64).toNat := by
              rw [hroom1_nat]; omega
            have ih_exec := ih eChild m1 childPtr (off + 1#64) (room - 1#64) rest
              hready_child hrest_m1 hexact_rest hcap_child hbound_child
            have hwiden : ∀ a,
                SpanSet ⟨dst + (off + 1#64).toNat, v.span rest⟩ a →
                SpanSet ⟨dst + off.toNat, (v.words rest).length + 1⟩ a := by
              intro a ha
              unfold SpanSet at ha ⊢
              rw [hoff1_nat] at ha
              simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at ha ⊢
              omega
            refine (ih_exec.widenW hwiden).mono ?_
            intro rv mm ⟨hrv, hlast⟩
            rw [← hlen_rest] at hrv
            refine ⟨hrv, ?_⟩
            intro a ha
            rw [hlast a ha]
            dsimp only [heap]
            rw [hoff1_nat, ← Nat.add_assoc, update_step]
          have hexec := byte_path_sound hv hlim himg hdst hcap hroom_pos hbw_lt
            hwrap htag hword hchild hchild_lt hrec_fn root (initialFrame cfg) ctx
            (fun _ => 8) (heap m) lv0 rfl rfl rfl rfl (fun h => by cases h)
            (fun _ h => by cases h) (fun _ h => by cases h)
            (fun _ h => by cases h) (fun _ h => by cases h) (fun _ h => by cases h)
            (Agree.refl (heap m)) hf0 hpb_ev hws_le
          have hspan_eq : (v.words rest).length + 1 = v.span x := by omega
          rw [hspan_eq] at hexec
          refine hexec.mono ?_
          intro ret last ⟨hret, hlast⟩
          rw [← hwords_cons] at hlast
          exact ⟨hret, fun a ha => hlast a ha⟩
  · intro ctx m imgSpan outPtr dst off room hctx hbad
    have hp_invalid := hplans off room
    have hnot : ¬ (off.toNat + room.toNat ≤ cfg.capacity) := by omega
    simp only [hnot, ite_false] at hp_invalid
    have hpt_ev : (followWriter cfg false root (initialFrame cfg)).eval off room = .refuse := by
      rw [hpt]; exact hp_invalid.1
    let lv0 : LiveVals := {
      arena := ctx.reg cfg.regs[0]!
      xs := outPtr
      dst := dst
      off := off
      room := room
    }
    have hf0 : FrameHolds limit cfg.sp (fun _ => 8) ctx lv0 (initialFrame cfg) :=
      initialFrame_holds hctx
    have hexec := refuse_path_sound hv (limit := limit)
      (R := UnionSpan imgSpan ⟨dst, cfg.capacity⟩) (root := root) root
      (initialFrame cfg) ctx (fun _ => 8) (heap m) lv0 rfl rfl rfl hf0 hpt_ev
    exact hexec.mono (fun ret last ⟨hret, hlast⟩ => ⟨hret, fun a ha => hlast a ha⟩)

/-! ### Common 64-bit native `LinkedWriter` specialization -/

/-- Native 64-bit `WriterCfg` constructor for ARM64 (`arm = true`, `sp = 31`,
    `regs = [0, 1, 2, 3, 4]`) and SysV x86-64 (`arm = false`, `sp = 4`,
    `regs = [7, 6, 2, 1, 8]`) over `HaleTrace.Tree`s produced by
    `HaleTrace.followARM` or `HaleTrace.followSysV`. -/
def nativeWriterCfg (arm : Bool) (capacity : Nat)
    (selfId createId setId releaseId : Int)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat) : WriterCfg := {
  bits := 64
  ptrBytes := 8
  capacity := capacity
  selfId := selfId
  createId := createId
  setId := setId
  releaseId := releaseId
  sp := if arm then 31 else 4
  regs := if arm then [0, 1, 2, 3, 4] else [7, 6, 2, 1, 8]
  xsSlot := xsSlot
  dstSlot := dstSlot
  offSlot := offSlot
  roomSlot := roomSlot
  byteTag := byteTag
  tailSlot := tailSlot
}

/-- Construct a 64-bit native `LinkedWriter` directly from a `HaleTrace.Tree`
    (from `followARM` or `followSysV`) and its verified `ValidPlans`. -/
def nativeLinkedWriter (arm : Bool) (capacity : Nat)
    (selfId createId setId releaseId : Int)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat)
    (root : Tree) (pt pb : WriterPlan)
    {A : Type} (v : HaleIR.Structural.Output.View A) (image : A → Image)
    (hstream : StreamImage v image byteTag tailSlot)
    (hread : readWriterTree
      (nativeWriterCfg arm capacity selfId createId setId releaseId
        xsSlot dstSlot offSlot roomSlot byteTag tailSlot) root = some (pt, pb))
    (hplans : ValidPlans capacity pt pb) :
    LinkedWriter 64 8 capacity v image :=
  linkedWriterOfTree
    (nativeWriterCfg arm capacity selfId createId setId releaseId
      xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
    (2^64) root pt pb v image hstream (Nat.le_refl _) hread hplans

/-! ### Pure-kernel `ValidPlans` arithmetic rewrite lemmas -/

namespace GuardLemmas

theorem flipped_lt_nat (x y : W) :
    ((x ^^^ BitVec.ofNat 64 9223372036854775808).slt
     (y ^^^ BitVec.ofNat 64 9223372036854775808)) = decide (x.toNat < y.toNat) :=
  flipped_lt_iff x y

theorem flipped_lit_lt_nat (n : Nat) (y : W) :
    ((BitVec.ofNat 64 (n ^^^ 9223372036854775808)).slt
     (y ^^^ BitVec.ofNat 64 9223372036854775808)) =
    decide (n % 2^64 < y.toNat) := by
  have h : BitVec.ofNat 64 (n ^^^ 9223372036854775808) =
      (BitVec.ofNat 64 n) ^^^ BitVec.ofNat 64 9223372036854775808 := by
    apply BitVec.eq_of_toNat_eq
    simp [BitVec.toNat_xor, BitVec.toNat_ofNat]
  rw [h, flipped_lt_iff, BitVec.toNat_ofNat]

theorem flipped_lt_lit_nat (x : W) (n : Nat) :
    ((x ^^^ BitVec.ofNat 64 9223372036854775808).slt
     (BitVec.ofNat 64 (n ^^^ 9223372036854775808))) =
    decide (x.toNat < n % 2^64) := by
  have h : BitVec.ofNat 64 (n ^^^ 9223372036854775808) =
      (BitVec.ofNat 64 n) ^^^ BitVec.ofNat 64 9223372036854775808 := by
    apply BitVec.eq_of_toNat_eq
    simp [BitVec.toNat_xor, BitVec.toNat_ofNat]
  rw [h, flipped_lt_iff, BitVec.toNat_ofNat]

theorem flipped_le_nat (x y : W) :
    ((x ^^^ BitVec.ofNat 64 9223372036854775808).sle
     (y ^^^ BitVec.ofNat 64 9223372036854775808)) = decide (x.toNat ≤ y.toNat) := by
  have h1 : ∀ a b : W, a.sle b = !(b.slt a) := by
    intro a b
    unfold BitVec.sle BitVec.slt
    by_cases h : b.toInt < a.toInt
    · rw [decide_eq_true h, decide_eq_false (by omega)]; rfl
    · rw [decide_eq_false h, decide_eq_true (by omega)]; rfl
  rw [h1, flipped_lt_iff]
  by_cases h : y.toNat < x.toNat
  · rw [decide_eq_true h, decide_eq_false (by omega)]; rfl
  · rw [decide_eq_false h, decide_eq_true (by omega)]; rfl

theorem flipped_lit_le_nat (n : Nat) (y : W) :
    ((BitVec.ofNat 64 (n ^^^ 9223372036854775808)).sle
     (y ^^^ BitVec.ofNat 64 9223372036854775808)) =
    decide (n % 2^64 ≤ y.toNat) := by
  have h : BitVec.ofNat 64 (n ^^^ 9223372036854775808) =
      (BitVec.ofNat 64 n) ^^^ BitVec.ofNat 64 9223372036854775808 := by
    apply BitVec.eq_of_toNat_eq
    simp [BitVec.toNat_xor, BitVec.toNat_ofNat]
  rw [h, flipped_le_nat, BitVec.toNat_ofNat]

theorem flipped_le_lit_nat (x : W) (n : Nat) :
    ((x ^^^ BitVec.ofNat 64 9223372036854775808).sle
     (BitVec.ofNat 64 (n ^^^ 9223372036854775808))) =
    decide (x.toNat ≤ n % 2^64) := by
  have h : BitVec.ofNat 64 (n ^^^ 9223372036854775808) =
      (BitVec.ofNat 64 n) ^^^ BitVec.ofNat 64 9223372036854775808 := by
    apply BitVec.eq_of_toNat_eq
    simp [BitVec.toNat_xor, BitVec.toNat_ofNat]
  rw [h, flipped_le_nat, BitVec.toNat_ofNat]

theorem mask8_eq (x : W) : x &&& mask 8 = x := by
  rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]

theorem slt_toInt (x y : W) : x.slt y = decide (x.toInt < y.toInt) := rfl

theorem sle_toInt (x y : W) : x.sle y = decide (x.toInt ≤ y.toInt) := rfl

theorem toInt_zero64 : (BitVec.ofNat 64 0).toInt = 0 := rfl

theorem toInt_neg1_64 : (BitVec.ofNat 64 18446744073709551615).toInt = -1 := rfl

theorem xor_msb_toInt (z : W) :
    (z ^^^ BitVec.ofNat 64 9223372036854775808).toInt = (z.toNat : Int) - 9223372036854775808 := by
  have hz := z.isLt
  have hq := Nat.xor_div_two_pow (a := z.toNat) (b := 2^63) (n := 63)
  have hm := Nat.xor_mod_two_pow (a := z.toNat) (b := 2^63) (n := 63)
  rw [show 2^63 / 2^63 = 1 from rfl] at hq
  rw [show 2^63 % 2^63 = 0 from rfl, Nat.xor_zero] at hm
  have hdiv := (Nat.div_add_mod (z.toNat ^^^ 2^63) (2^63)).symm
  have hdivz := (Nat.div_add_mod z.toNat (2^63)).symm
  have hbit : z.toNat / 2^63 = 0 ∨ z.toNat / 2^63 = 1 := by omega
  have hpow : BitVec.ofNat 64 9223372036854775808 = BitVec.ofNat 64 (2^63) := rfl
  have htoNat : (z ^^^ BitVec.ofNat 64 (2^63)).toNat = z.toNat ^^^ 2^63 := by
    simp [BitVec.toNat_xor, BitVec.toNat_ofNat]
  rw [hpow, BitVec.toInt_eq_toNat_cond, htoNat]
  rcases hbit with h0 | h1
  · rw [h0] at hq
    simp only [Nat.zero_xor] at hq
    split <;> omega
  · rw [h1, Nat.xor_self] at hq
    split <;> omega

theorem xor_msb_toInt_comm (z : W) :
    (BitVec.ofNat 64 9223372036854775808 ^^^ z).toInt = (z.toNat : Int) - 9223372036854775808 := by
  rw [BitVec.xor_comm]; exact xor_msb_toInt z

theorem toInt_eq64 (x : W) :
    x.toInt = if x.toNat < 9223372036854775808 then (x.toNat : Int)
      else (x.toNat : Int) - 18446744073709551616 := by
  have hx : x.toNat < 18446744073709551616 := x.isLt
  rw [BitVec.toInt_eq_toNat_cond, show (2^64 : Nat) = 18446744073709551616 by decide]
  split <;> split <;> omega

theorem toNat_sub64 (x y : W) :
    (x - y).toNat = if y.toNat ≤ x.toNat then x.toNat - y.toNat
      else x.toNat + 18446744073709551616 - y.toNat := by
  have hx : x.toNat < 18446744073709551616 := x.isLt
  have hy : y.toNat < 18446744073709551616 := y.isLt
  rw [BitVec.toNat_sub, show (2^64 : Nat) = 18446744073709551616 by decide]
  split <;> omega

theorem toNat_add64 (x y : W) :
    (x + y).toNat = if x.toNat + y.toNat < 18446744073709551616 then x.toNat + y.toNat
      else x.toNat + y.toNat - 18446744073709551616 := by
  have hx : x.toNat < 18446744073709551616 := x.isLt
  have hy : y.toNat < 18446744073709551616 := y.isLt
  rw [BitVec.toNat_add, show (2^64 : Nat) = 18446744073709551616 by decide]
  split <;> omega

theorem toNat_ofNat64 (n : Nat) :
    (BitVec.ofNat 64 n).toNat = n % 18446744073709551616 :=
  BitVec.toNat_ofNat n 64

theorem beq64_nat (x y : W) : (x == y) = decide (x.toNat = y.toNat) := by
  by_cases h : x.toNat = y.toNat
  · rw [decide_eq_true h, beq_iff_eq]; exact BitVec.eq_of_toNat_eq h
  · rw [decide_eq_false h, beq_eq_false_iff_ne]
    intro heq; exact h (congrArg BitVec.toNat heq)

private theorem bor_high_bit (x y : W) :
    2^63 ≤ (x ||| y).toNat ↔ (2^63 ≤ x.toNat ∨ 2^63 ≤ y.toNat) := by
  have hx := x.isLt
  have hy := y.isLt
  have hxy := (x ||| y).isLt
  have hq := Nat.or_div_two_pow (a := x.toNat) (b := y.toNat) (n := 63)
  simp only [BitVec.toNat_or] at hxy ⊢
  have hdiv_xy := (Nat.div_add_mod (x.toNat ||| y.toNat) (2^63)).symm
  have hmod_xy : (x.toNat ||| y.toNat) % 2^63 < 2^63 := Nat.mod_lt _ (by decide)
  have hmod_x : x.toNat % 2^63 < 2^63 := Nat.mod_lt _ (by decide)
  have hmod_y : y.toNat % 2^63 < 2^63 := Nat.mod_lt _ (by decide)
  have hbx : x.toNat / 2^63 = 0 ∨ x.toNat / 2^63 = 1 := by omega
  have hby : y.toNat / 2^63 = 0 ∨ y.toNat / 2^63 = 1 := by omega
  rcases hbx with hx0 | hx1
  · rw [hx0] at hq
    rcases hby with hy0 | hy1
    · rw [hy0] at hq; simp at hq; omega
    · rw [hy1] at hq; simp at hq; omega
  · rw [hx1] at hq
    rcases hby with hy0 | hy1
    · rw [hy0] at hq; simp at hq; omega
    · rw [hy1] at hq; simp at hq; omega

theorem bor_toInt_neg (x y : W) :
    ((x ||| y).toInt < 0) ↔ (x.toInt < 0 ∨ y.toInt < 0) := by
  have neg_iff : ∀ z : W, z.toInt < 0 ↔ 2^63 ≤ z.toNat := by
    intro z; have := z.isLt
    rw [BitVec.toInt_eq_toNat_cond]; split <;> omega
  rw [neg_iff, neg_iff, neg_iff]
  exact bor_high_bit x y

theorem bor_toInt_le_neg1 (x y : W) :
    ((x ||| y).toInt ≤ -1) ↔ (x.toInt < 0 ∨ y.toInt < 0) := by
  have : ((x ||| y).toInt ≤ -1) ↔ ((x ||| y).toInt < 0) := by omega
  rw [this]; exact bor_toInt_neg x y

theorem bor_toInt_gt_neg1 (x y : W) :
    (-1 < (x ||| y).toInt) ↔ (0 ≤ x.toInt ∧ 0 ≤ y.toInt) := by
  have h := bor_toInt_neg x y
  constructor
  · intro h1
    have hn : ¬ ((x ||| y).toInt < 0) := by omega
    rw [h] at hn; omega
  · intro h1
    have hn : ¬ (x.toInt < 0 ∨ y.toInt < 0) := by omega
    rw [← h] at hn; omega

theorem bor_toInt_nonneg (x y : W) :
    (0 ≤ (x ||| y).toInt) ↔ (0 ≤ x.toInt ∧ 0 ≤ y.toInt) := by
  have : (0 ≤ (x ||| y).toInt) ↔ (-1 < (x ||| y).toInt) := by omega
  rw [this]; exact bor_toInt_gt_neg1 x y

theorem toNat_and_msb64 (z : W) :
    (z &&& BitVec.ofNat 64 9223372036854775808).toNat =
      if z.toNat < 9223372036854775808 then 0 else 9223372036854775808 := by
  have hz := z.isLt
  have hq := Nat.and_div_two_pow (a := z.toNat) (b := 2^63) (n := 63)
  have hm := Nat.and_mod_two_pow (a := z.toNat) (b := 2^63) (n := 63)
  rw [show 2^63 / 2^63 = 1 from rfl] at hq
  rw [show 2^63 % 2^63 = 0 from rfl, Nat.and_zero] at hm
  have hdiv := (Nat.div_add_mod (z.toNat &&& 2^63) (2^63)).symm
  have hdivz := (Nat.div_add_mod z.toNat (2^63)).symm
  have hbit : z.toNat / 2^63 = 0 ∨ z.toNat / 2^63 = 1 := by omega
  have htoNat : (z &&& BitVec.ofNat 64 9223372036854775808).toNat = z.toNat &&& 9223372036854775808 := by
    simp [BitVec.toNat_and, BitVec.toNat_ofNat]
  rw [show (2^63 : Nat) = 9223372036854775808 from rfl] at hq hm hdiv hdivz hbit
  rw [htoNat]
  rcases hbit with h0 | h1
  · rw [h0, Nat.zero_and] at hq; split <;> omega
  · rw [h1, Nat.and_self] at hq; split <;> omega

theorem toNat_and_msb64_comm (z : W) :
    (BitVec.ofNat 64 9223372036854775808 &&& z).toNat =
      if z.toNat < 9223372036854775808 then 0 else 9223372036854775808 := by
  rw [BitVec.and_comm]; exact toNat_and_msb64 z

theorem toNat_bor_lt_msb64 (x y : W) :
    ((x ||| y).toNat < 9223372036854775808) ↔
      (x.toNat < 9223372036854775808 ∧ y.toNat < 9223372036854775808) := by
  have h := bor_high_bit x y
  have hx := x.isLt; have hy := y.isLt; have hxy := (x ||| y).isLt
  constructor <;> intro h1 <;> omega

end GuardLemmas

open Lean Meta Elab Term in
scoped elab "checkedVal " t:term : term => do
  let input ← elabTerm t none
  synthesizeSyntheticMVarsNoPostponing
  let input ← instantiateMVars input
  let .step rhs _ _ _ ← Lean.Meta.Tactic.Cbv.cbvEntry input | throwError "cannot reduce value"
  let goal ← mkEq input rhs
  let proof ← mkDecideProof goal
  let name ← withOptions (Elab.async.set · false) <| mkAuxLemma [] goal proof
  return mkConst name

end HaleTrace.Output
