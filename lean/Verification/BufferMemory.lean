/- Specialization of the application relation to the little-endian
   byte heap shared by linked implementations. No host address or
   instruction sequence is selected here. -/
namespace HaleIR.Buffer.LittleEndian
open HaleCore.Ownership

def memory (bytes : HaleMemory.Bytes) : Memory := fun a => bytes a.toNat

def pad (b : Fin 8 → BitVec 8) : HaleMemory.Bytes :=
  fun i => if h : i < 8 then b ⟨i, h⟩ else 0

def view (v : View) : View :=
  {v with decode := fun b => BitVec.ofNat 64 (HaleMemory.readLE (pad b) 0 8)}

def codec (v : View) : Codec (view v) where
  encode x k := HaleMemory.octets x.toNat k.val
  roundTrip x := by
    change BitVec.ofNat 64
      (HaleMemory.readLE (pad (fun k => HaleMemory.octets x.toNat k.val)) 0 8) = x
    rw [HaleMemory.readBytes (x := x.toNat) (by
      intro i hi
      simp [pad, hi])]
    rw [Nat.mod_eq_of_lt (show x.toNat < 256^8 from x.isLt), BitVec.ofNat_toNat, BitVec.setWidth_eq]

theorem store (v : View) (d : Output) (m : HaleMemory.Bytes) (x : W)
    (fits : d.addr.toNat + 8 ≤ 2^64) :
    put (codec v) d (memory m) x =
      memory (HaleMemory.replace m ⟨d.addr.toNat, 8⟩ (HaleMemory.octets x.toNat)) := by
  funext p
  unfold put memory HaleMemory.replace
  by_cases h : (p - d.addr).toNat < 8
  · have eq : p.toNat = (p - d.addr).toNat + d.addr.toNat := by
      have sum := BitVec.toNat_add_of_lt (x := p - d.addr) (y := d.addr) (by omega)
      rwa [BitVec.sub_add_cancel] at sum
    have inside : (HaleMemory.Span.mk d.addr.toNat 8).contains p.toNat := by
      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]
      omega
    rw [dite_eq_left h, ite_eq_left inside]
    change HaleMemory.octets x.toNat (p - d.addr).toNat =
      HaleMemory.octets x.toNat (p.toNat - d.addr.toNat)
    congr 1
    omega
  · have outside : ¬ (HaleMemory.Span.mk d.addr.toNat 8).contains p.toNat := by
      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]
      intro ⟨lo, hi⟩
      rw [BitVec.toNat_sub_of_le (BitVec.le_def.mpr lo)] at h
      omega
    rw [dite_eq_right h, ite_eq_right outside]

theorem agree {x y : HaleMemory.Bytes} {p q n : Nat}
    (same : ∀ i, i < n → x (p+i) = y (q+i)) :
    HaleMemory.readLE x p n = HaleMemory.readLE y q n := by
  induction n generalizing p q with
  | zero => rfl
  | succ n ih =>
    have head := same 0 (by omega)
    have tail : ∀ i, i < n → x (p+1+i) = y (q+1+i) := by
      intro i hi
      rw [Nat.add_assoc, Nat.add_assoc, Nat.add_comm 1]
      exact same (i+1) (by omega)
    rw [HaleMemory.readLE, HaleMemory.readLE, show x p = y q from head, ih tail]

def Fits (s : Shape) (v : View) : Prop :=
  ∀ p n, s.widths[p]? = some (some n) → (v.base p).toNat + 8*n ≤ 2^64

variable {s : Shape} {v : View} {p j n : Nat}

theorem address (fits : Fits s v) (port : s.widths[p]? = some (some n)) (lt : j < n) :
    (v.addr p j).toNat = (v.base p).toNat + 8*j ∧ (v.addr p j).toNat + 8 ≤ 2^64 := by
  have bound := fits _ _ port
  have off : (BitVec.ofNat 64 (8*j)).toNat = 8*j :=
    Nat.mod_eq_of_lt (by omega)
  have add := BitVec.toNat_add_of_lt (x := v.base p) (y := BitVec.ofNat 64 (8*j)) (by omega)
  unfold View.addr
  rw [add, off]
  omega

theorem read (m : HaleMemory.Bytes) (fits : Fits s v)
    (port : s.widths[p]? = some (some n)) (lt : j < n) :
    (view v).load (memory m) (p, some j) =
      BitVec.ofNat 64 (HaleMemory.readLE m ((v.base p).toNat + 8*j) 8) := by
  obtain ⟨eq, size⟩ := address fits port lt
  change BitVec.ofNat 64 (HaleMemory.readLE
    (pad (fun k => m (v.addr p j + BitVec.ofNat 64 k.val).toNat)) 0 8) = _
  apply congrArg (BitVec.ofNat 64)
  apply agree
  intro i hi
  have off : (BitVec.ofNat 64 i).toNat = i := Nat.mod_eq_of_lt (by omega)
  have add := BitVec.toNat_add_of_lt (x := v.addr p j) (y := BitVec.ofNat 64 i) (by omega)
  simp [pad, hi, add, off, eq]

def destination (a : Assignment s) (v : View) : Nat :=
  (v.base a.port).toNat + 8 * (Assignment.subscript a.index).toNat

def update (a : Assignment s) (v : View) (m : HaleMemory.Bytes) : HaleMemory.Bytes :=
  let x : W := eval (inputs s (view v) (memory m)) a.value
  HaleMemory.replace m ⟨destination a v, 8⟩ (HaleMemory.octets x.toNat)

def observed (a : Assignment s) (v : View) (m : HaleMemory.Bytes) : W :=
  BitVec.ofNat 64 (HaleMemory.readLE (update a v m) (destination a v) 8)

def Projected (a : Assignment s) (expanded : Expr s.reads.length .word) : Prop :=
  ∀ v m, Fits s v →
    let ρ := inputs s (view v) (memory m)
    let x : W := eval ρ a.value
    let dst := destination a v
    let updated := update a v m
    a.after (codec v) (memory m) = memory updated ∧
    a.run (codec v) (memory m) = some (eval ρ expanded, memory updated) ∧
    HaleMemory.readLE updated dst 8 = x.toNat ∧
    (∀ q, ¬ (HaleMemory.Span.mk dst 8).contains q → updated q = m q) ∧
    (∀ p j, (p, some j) ∈ s.reads →
      (view v).load (memory m) (p, some j) =
        BitVec.ofNat 64 (HaleMemory.readLE m ((v.base p).toNat + 8*j) 8)) ∧
    ∀ r ∈ s.loads, ∃ k : Fin s.reads.length, k.val = r.slot ∧
      ρ k = BitVec.ofNat 64 (HaleMemory.readLE m
        ((v.base r.port).toNat + 8 * r.subscript.toNat) 8)

theorem checked {a : Assignment s} {expanded : Expr s.reads.length .word}
    (ok : a.Safe expanded) : Projected a expanded := by
  intro v m fits
  obtain ⟨port, _, lt, _⟩ := ok.bounds
  obtain ⟨loc, size⟩ := address fits port lt
  have eq := store v (a.target (view v)) m (eval (inputs s (view v) (memory m)) a.value) size
  change ((a.target (view v)).addr).toNat = _ at loc
  rw [loc] at eq
  refine ⟨eq, ?_, ?_, fun _ h => HaleMemory.outside h _ _, ?_, ?_⟩
  · rw [ok.result]
    unfold Assignment.after
    rw [eq]
    rfl
  · unfold update
    rw [HaleMemory.readWritten]
    exact Nat.mod_eq_of_lt (BitVec.isLt _)
  · intro p j hit
    obtain ⟨_, arg, bound⟩ := inRange ok.all.1 hit
    exact read m fits arg bound
  · intro r hit
    obtain ⟨_, slot, _, arg, bound⟩ := loaded ok.all.1 hit
    obtain ⟨lt, item⟩ := List.getElem?_eq_some_iff.mp slot
    refine ⟨⟨r.slot, lt⟩, rfl, ?_⟩
    change (view v).load (memory m) s.reads[r.slot] = _
    rw [item]
    exact read m fits arg bound

variable {a : Assignment s} {expanded reference : Expr s.reads.length .word}

theorem observation (project : Projected a expanded) (m : HaleMemory.Bytes) (fit : Fits s v) :
    observed a v m = eval (inputs s (view v) (memory m)) a.value := by
  unfold observed
  rw [(project v m fit).2.2.1, BitVec.ofNat_toNat, BitVec.setWidth_eq]

/-- One comparison between the pre-state reference and the result
decoded from the destination bytes. The same evidence identifies
the actual return and its frame, and survives external failure under
a separate write contract. -/
structure Transfer (a : Assignment s) (expanded reference : Expr s.reads.length .word)
    (lo hi : Int) : Prop where
  source : a.Transfer expanded reference lo hi
  projection : Projected a expanded
  outcome : ∀ v m, Fits s v →
    let x : W := eval (inputs s (view v) (memory m)) reference
    let y := observed a v m
    a.run (codec v) (memory m) = some (x - y, memory (update a v m)) ∧
    lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ hi ∧
    (∀ out i j, Error y out i j → Error x out (lo+i) (hi+j)) ∧
    (∀ P c heap loans i, a.Placement (view v) P c heap loans i →
      Live c (v.allocation a.port).arena ∧ i = (v.allocation a.port).arena.inst ∧
      Preserved a.inputShape (view v) (memory m) (memory (update a v m))) ∧
    ∀ P c heap loans i after, Layout a.inputShape (view v) P c heap loans i →
      Frame a.inputShape (view v) heap (memory m) (memory after) →
      lo ≤ x.toInt - (observed a v after).toInt ∧
      x.toInt - (observed a v after).toInt ≤ hi

theorem compose {lo hi : Int} (ok : a.Safe expanded) (project : Projected a expanded)
    (comparison : expanded = .sub reference a.value)
    (bound : ∀ ρ, lo ≤ (eval ρ reference : W).toInt - (eval ρ a.value : W).toInt ∧
        (eval ρ reference : W).toInt - (eval ρ a.value : W).toInt ≤ hi) :
    Transfer a expanded reference lo hi := by
  subst expanded
  have source := Assignment.compose ok bound
  refine ⟨source, project, ?_⟩
  intro v m fits
  have bytes := project v m fits
  have accuracy := bound (inputs s (view v) (memory m))
  simp only [observation project m fits]
  refine ⟨?_, accuracy.1, accuracy.2, ?_, ?_, ?_⟩
  · exact bytes.2.1
  · exact source.2.1.2.2.2.1 (view v) (memory m)
  · intro P c heap loans i place
    obtain ⟨live, owner, same, _⟩ := ok.preserved _ (codec v) (memory m) _ _ _ _ _ place
    rw [bytes.1] at same
    exact ⟨live, owner, same⟩
  · intro P c heap loans i after l frame
    have unchanged : inputs s (view v) (memory after) = inputs s (view v) (memory m) :=
      (l.keeps frame).agree ok.reads
    rw [observation project after fits, unchanged]
    exact accuracy

end HaleIR.Buffer.LittleEndian
