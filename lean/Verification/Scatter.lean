/- A sequence of independent writes to one fixed output. All source
   loads and arithmetic refer to the pre-state. No assumption about
   the input/output bases is needed for the typed result. -/
namespace HaleIR.Buffer.Scatter
open HaleCore HaleCore.Ownership

variable {s : Shape} {v : View} {a b : Assignment s} {m : Memory}

structure Program (s : Shape) where
  port : Nat
  stores : List (Assignment s)
  result : Expr (s.reads.length + stores.length) .word

def offset (a : Assignment s) : Address :=
  BitVec.ofNat 64 (8 * (Assignment.subscript a.index).toNat)

def apart (a b : Assignment s) : Prop :=
  a.port = b.port ∧ 8 ≤ offset a - offset b ∧ 8 ≤ offset b - offset a

instance (a b : Assignment s) : Decidable (apart a b) := by
  unfold apart
  infer_instance

theorem keeps {codec : Codec v} {x : W} (disjoint : apart a b) :
    (a.target v).word v (put codec (b.target v) m x) = (a.target v).word v m := by
  obtain ⟨port, ab, ba⟩ := disjoint
  unfold Output.word
  apply congrArg v.decode
  funext i
  apply Classical.byContradiction
  intro changed
  obtain ⟨k, hk, eq⟩ := put_frame _ changed
  have hi : BitVec.ofNat 64 i.val < 8 := by
    have h := i.isLt
    bv_omega
  change (v.base b.port + offset b + k) = (v.base a.port + offset a + _) at eq
  rw [port] at eq
  bv_omega

def commit (ρ : Inputs s.reads.length) (codec : Codec v) :
    List (Assignment s) → Memory → Memory
  | [], m => m
  | a :: rest, m => commit ρ codec rest (put codec (a.target v) m (eval ρ a.value))

variable {stores : List (Assignment s)} {ρ : Inputs s.reads.length} {codec : Codec v}

theorem untouched (free : ∀ b ∈ stores, apart a b) :
    (a.target v).word v (commit ρ codec stores m) = (a.target v).word v m := by
  induction stores generalizing m with
  | nil => rfl
  | cons b bs ih =>
    rw [commit, ih (fun c hc => free c (by simp [hc])), keeps (free b (by simp))]

theorem written (distinct : stores.Pairwise apart) (hit : a ∈ stores) :
    (a.target v).word v (commit ρ codec stores m) = eval ρ a.value := by
  induction stores generalizing m with
  | nil => contradiction
  | cons b bs ih =>
    obtain ⟨head, tail⟩ := List.pairwise_cons.mp distinct
    rcases List.mem_cons.mp hit with rfl | rest
    · rw [commit, untouched head, put_read]
    · rw [commit, ih tail rest]

theorem footprint : Writes (fun x => ∃ a ∈ stores, ∃ k : Address,
    k < 8 ∧ (a.target v).addr + k = x) m (commit ρ codec stores m) := by
  induction stores generalizing m with
  | nil => exact fun _ h => absurd rfl h
  | cons a rest ih =>
    intro x changed
    rw [commit] at changed
    let next := put codec (a.target v) m (eval ρ a.value)
    by_cases h : next x = m x
    · rw [← h] at changed
      obtain ⟨b, hb, diff⟩ := ih (m := next) _ changed
      exact ⟨b, by simp [hb], diff⟩
    · exact ⟨a, by simp, put_frame _ h⟩

variable {p : Program s}

def Program.valid (p : Program s) : Bool :=
  decide (p.stores.Pairwise apart) &&
  p.stores.all (fun a => decide (a.port = p.port) && a.valid)

def extend {n k : Nat} (ρ : Inputs n) (words : List W) : Inputs (n+k) :=
  fun i => if h : i.val < n then ρ ⟨i.val,h⟩ else words[i.val-n]?.getD 0

def Program.after (p : Program s) (codec : Codec v) (m : Memory) : Memory :=
  commit (inputs s v m) codec p.stores m

def Program.run (p : Program s) (codec : Codec v) (m : Memory) : Option (W × Memory) :=
  if s.valid && p.valid then
    let post := p.after codec m
    let words := p.stores.map (fun a => (a.target v).word v post)
    some (eval (extend (inputs s v m) words) p.result, post)
  else none

def Program.writes (p : Program s) (v : View) (m after : Memory) : Prop :=
  Writes (fun x => ∃ a ∈ p.stores, ∃ k : Address, k < 8 ∧ (a.target v).addr + k = x)
    m after

/-- Any implementation, even one that fails after a partial write,
can discharge the input frame by confining writes to the output words. -/
def OutputFrame (p : Program s) : Prop :=
  ∀ v m after, p.writes v m after → ∀ a ∈ p.stores, ∀ P c heap loans i,
    a.Placement v P c heap loans i → Frame a.inputShape v heap m after

theorem frameOf (ready : ∀ a ∈ p.stores, a.Safe a.value)
    (samePort : ∀ a ∈ p.stores, a.port = p.port) : OutputFrame p := by
  intro v m after writes a ha P c heap loans i place
  obtain ⟨layout, _, sep⟩ := place
  refine ⟨fun alloc => alloc = v.allocation a.port, ?_, sep⟩
  intro x changed
  obtain ⟨b, hb, k, hk, rfl⟩ := writes _ changed
  obtain ⟨port, _, size, _⟩ := (ready b hb).bounds
  have region := (layout _ _ port).2 _ size
  exact ⟨_, _, region k hk, congrArg v.allocation ((samePort b hb).trans (samePort a ha).symm)⟩

structure Safe (p : Program s) (expanded : Expr s.reads.length .word) : Prop where
  shape : Buffer.Safe s
  stores : ∀ a ∈ p.stores, a.Safe a.value
  samePort : ∀ a ∈ p.stores, a.port = p.port
  result : ∀ v (codec : Codec v) m,
    p.run codec m = some (eval (inputs s v m) expanded, p.after codec m)
  written : ∀ v (codec : Codec v) m, ∀ a ∈ p.stores,
    (a.target v).word v (p.after codec m) = eval (inputs s v m) a.value
  footprint : ∀ v (codec : Codec v) m, p.writes v m (p.after codec m)
  externalFrame : OutputFrame p
  preserved : ∀ v (codec : Codec v) m, ∀ a ∈ p.stores, ∀ P c heap loans i,
    a.Placement v P c heap loans i →
      Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
      Preserved a.inputShape v m (p.after codec m) ∧
      inputs s v (p.after codec m) = inputs s v m

variable {expanded : Expr s.reads.length .word}

theorem checked (shape : Buffer.Safe s) (ready : ∀ a ∈ p.stores, a.Safe a.value)
    (valid : p.valid = true)
    (subst : ∀ ρ, eval (extend ρ (p.stores.map (fun a => eval ρ a.value))) p.result =
      eval ρ expanded) : Safe p expanded := by
  have h := valid
  simp only [Program.valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at h
  have samePort : ∀ a ∈ p.stores, a.port = p.port := fun a ha => (h.2 a ha).1
  refine ⟨shape, ready, samePort, ?_, fun _ _ _ _ hit => written h.1 hit,
    fun _ _ _ => footprint, frameOf ready samePort, ?_⟩
  · intro v codec m
    have same : p.stores.map (fun a => (a.target v).word v (p.after codec m)) =
        p.stores.map (fun a => eval (inputs s v m) a.value) :=
      List.map_congr_left (fun _ hit => written h.1 hit)
    simp only [Program.run, shape.1, valid, Bool.and_self, ↓reduceIte, same, subst]
  intro v codec m a ha P c heap loans i place
  have frame := frameOf ready samePort v m (p.after codec m) footprint a ha P c heap loans i place
  obtain ⟨layout, priv, _⟩ := place
  have kept := (a.input_layout layout).keeps frame
  have grant := (layout _ _ (ready a ha).bounds.1).1
  rw [← samePort a ha]
  exact ⟨arena_lifetime grant.handle, grant.grant.resolve_right (priv _),
    kept, kept.agree (ready a ha).reads⟩

def Ensures (p : Program s) (expanded : Expr s.reads.length .word) (post : W → Prop) : Prop :=
  Safe p expanded ∧ ∀ v (codec : Codec v) m,
    ∃ y, p.run codec m = some (y, p.after codec m) ∧ post y

theorem ensures {post : W → Prop} (ok : Safe p expanded)
    (value : ∀ ρ, post (eval ρ expanded)) : Ensures p expanded post :=
  ⟨ok, fun v codec m => ⟨_, ok.result v codec m, value (inputs s v m)⟩⟩

open LittleEndian

def updateAll (ρ : Inputs s.reads.length) (v : View) :
    List (Assignment s) → HaleMemory.Bytes → HaleMemory.Bytes
  | [], m => m
  | a :: rest, m => updateAll ρ v rest
      (HaleMemory.replace m ⟨destination a v,8⟩ (HaleMemory.octets (eval ρ a.value : W).toNat))

theorem update_eq (m : HaleMemory.Bytes) (fits : Fits s v)
    (ready : ∀ a ∈ stores, a.Safe a.value) :
    commit ρ (LittleEndian.codec v) stores (memory m) = memory (updateAll ρ v stores m) := by
  induction stores generalizing m with
  | nil => rfl
  | cons a rest ih =>
    obtain ⟨port, _, bound, _⟩ := (ready a (by simp)).bounds
    obtain ⟨loc, size⟩ := address fits port bound
    have eq := store v (a.target (view v)) m (eval ρ a.value) size
    change ((a.target (view v)).addr).toNat = _ at loc
    rw [loc] at eq
    rw [commit, eq, updateAll]
    exact ih _ (fun b hit => ready b (by simp [hit]))

theorem unchanged {q : Nat} (m : HaleMemory.Bytes)
    (outside : ∀ a ∈ stores, ¬ (HaleMemory.Span.mk (destination a v) 8).contains q) :
    updateAll ρ v stores m q = m q := by
  induction stores generalizing m with
  | nil => rfl
  | cons a rest ih =>
    rw [updateAll, ih _ (fun b hit => outside b (by simp [hit]))]
    exact HaleMemory.outside (outside a (by simp)) _ _

def Program.update (p : Program s) (v : View) (m : HaleMemory.Bytes) : HaleMemory.Bytes :=
  updateAll (inputs s (view v) (memory m)) v p.stores m

def Program.observed (p : Program s) (a : Assignment s) (v : View) (m : HaleMemory.Bytes) : W :=
  BitVec.ofNat 64 (HaleMemory.readLE (p.update v m) (destination a v) 8)

/-- Reexecute the same byte transition. Each call reads the previous
heap, including any bytes written by the earlier calls. -/
def Program.iterate (p : Program s) (v : View) (m : HaleMemory.Bytes) :
    Nat → HaleMemory.Bytes
  | 0 => m
  | n+1 => p.update v (p.iterate v m n)

def StableInputs (p : Program s) : Prop :=
  ∀ v m n, Fits s v → ∀ a ∈ p.stores, ∀ P c heap loans i,
    a.Placement (view v) P c heap loans i →
    Preserved a.inputShape (view v) (memory m) (memory (p.iterate v m n)) ∧
    inputs s (view v) (memory (p.iterate v m n)) = inputs s (view v) (memory m)

theorem stable (ok : Safe p expanded)
    (same : ∀ v m, Fits s v → p.after (LittleEndian.codec v) (memory m) = memory (p.update v m)) :
    StableInputs p := by
  intro v m n fits a hit P c heap loans i place
  induction n with
  | zero => exact ⟨fun _ _ _ _ _ _ _ => rfl, rfl⟩
  | succ n ih =>
    obtain ⟨_, _, kept, eq⟩ :=
      ok.preserved _ (LittleEndian.codec v) (memory (p.iterate v m n)) _ hit _ _ _ _ _ place
    rw [same v _ fits] at kept eq
    exact ⟨fun t l width j lt k byte =>
      (kept t l width j lt k byte).trans (ih.1 t l width j lt k byte), eq.trans ih.2⟩

structure Projected (p : Program s) (expanded : Expr s.reads.length .word) : Prop where
  steps : ∀ a ∈ p.stores, LittleEndian.Projected a a.value
  after : ∀ v m, Fits s v → p.after (LittleEndian.codec v) (memory m) = memory (p.update v m)
  result : ∀ v m, Fits s v →
    p.run (LittleEndian.codec v) (memory m) = some (eval (inputs s (view v) (memory m)) expanded,
      memory (p.update v m))
  words : ∀ v m, Fits s v → ∀ a ∈ p.stores,
    p.observed a v m = eval (inputs s (view v) (memory m)) a.value
  frame : ∀ v m q, (∀ a ∈ p.stores, ¬ (HaleMemory.Span.mk (destination a v) 8).contains q) →
    p.update v m q = m q
  repeatFrame : ∀ v m n q, (∀ a ∈ p.stores, ¬ (HaleMemory.Span.mk (destination a v) 8).contains q) →
    p.iterate v m n q = m q
  repeatInputs : StableInputs p

theorem project (ok : Safe p expanded) : Projected p expanded := by
  have same : ∀ v m, Fits s v → p.after (LittleEndian.codec v) (memory m) = memory (p.update v m) :=
    fun _ _ fits => update_eq _ fits ok.stores
  refine ⟨fun _ hit => LittleEndian.checked (ok.stores _ hit), same, ?_, ?_,
    fun _ _ _ outside => unchanged _ outside, ?_, stable ok same⟩
  · intro v m fits
    rw [ok.result, same v m fits]
  · intro v m fits a hit
    obtain ⟨port, _, size, _⟩ := (ok.stores a hit).bounds
    have assigned := ok.written _ (LittleEndian.codec v) (memory m) a hit
    rw [same v m fits] at assigned
    exact Eq.trans (read (p.update v m) fits port size).symm assigned
  · intro v m n q outside
    induction n with
    | zero => rfl
    | succ n ih => exact (unchanged _ outside).trans ih

/-- Each entry compares one stored component to a pre-state
reference. Its interval describes that component alone. -/
structure Comparison (p : Program s) where
  slot : Fin p.stores.length
  reference : Expr s.reads.length .word
  lo : Int
  hi : Int

def Comparison.field (r : Comparison p) := p.stores.get r.slot

def Comparison.Bound (r : Comparison p) : Prop :=
  ∀ ρ, r.lo ≤ (eval ρ r.reference : W).toInt - (eval ρ r.field.value : W).toInt ∧
    (eval ρ r.reference : W).toInt - (eval ρ r.field.value : W).toInt ≤ r.hi

/-- Project the pre-state part of an expression and collect every
reference minus a direct post-state slot. Visit both sides of guards
and all arithmetic operands, including those multiplied by zero. -/
structure References (n : Nat) (t : Ty) where
  prior : Option (Expr n t)
  pairs : List (Nat × Expr n .word)

namespace References
variable {n : Nat} {a b c d : Ty}

def unary (f : Expr n a → Expr n b) (x : References n a) : References n b :=
  ⟨x.prior.map f, x.pairs⟩

def binary (f : Expr n a → Expr n b → Expr n c)
    (x : References n a) (y : References n b) : References n c :=
  ⟨f <$> x.prior <*> y.prior, x.pairs ++ y.pairs⟩

def ternary (f : Expr n a → Expr n b → Expr n c → Expr n d)
    (x : References n a) (y : References n b) (z : References n c) : References n d :=
  ⟨f <$> x.prior <*> y.prior <*> z.prior, x.pairs ++ y.pairs ++ z.pairs⟩

def collect {k : Nat} (pre : Nat) : {t : Ty} → Expr k t → References pre t
  | _, .lit x => ⟨some (.lit x), []⟩
  | _, .flag x => ⟨some (.flag x), []⟩
  | _, .arg i => ⟨if h : i.val < pre then some (.arg ⟨i.val, h⟩) else none, []⟩
  | _, .neg x => unary .neg (collect pre x)
  | _, .shl x k => unary (fun t => .shl t k) (collect pre x)
  | _, .shr x k => unary (fun t => .shr t k) (collect pre x)
  | _, .negated x => unary .negated (collect pre x)
  | _, .sub x y =>
      let left := collect pre x
      let both := binary .sub left (collect pre y)
      match y, left.prior with
      | .arg i, some e =>
          if pre ≤ i.val then { both with pairs := (i.val - pre, e) :: both.pairs } else both
      | _, _ => both
  | _, .add x y => binary .add (collect pre x) (collect pre y)
  | _, .mul x y => binary .mul (collect pre x) (collect pre y)
  | _, .band x y => binary .band (collect pre x) (collect pre y)
  | _, .bor x y => binary .bor (collect pre x) (collect pre y)
  | _, .bxor x y => binary .bxor (collect pre x) (collect pre y)
  | _, .eq x y => binary .eq (collect pre x) (collect pre y)
  | _, .lt x y => binary .lt (collect pre x) (collect pre y)
  | _, .le x y => binary .le (collect pre x) (collect pre y)
  | _, .both x y => binary .both (collect pre x) (collect pre y)
  | _, .either x y => binary .either (collect pre x) (collect pre y)
  | _, .repeatAdd x y z => ternary .repeatAdd (collect pre x) (collect pre y) (collect pre z)
  | _, .choose x y z => ternary .choose (collect pre x) (collect pre y) (collect pre z)

end References

/-- A reported slot needs an explicit observation. All its occurrences
must name the same reference, independent of which bounds were found. -/
def Comparison.Declared (r : Comparison p) : Prop :=
  let xs := (References.collect s.reads.length p.result).pairs.filterMap
    fun (slot, e) => if slot = r.slot.val then some e else none
  xs.isEmpty = false ∧ xs = List.replicate xs.length r.reference

/-- One status for the whole external operation. Its final heap is
observable on failure too. Success reports the destination words from
that heap, regardless of the external implementation's write order. -/
structure Call where
  failure : Option W
  after : HaleMemory.Bytes

def Call.word (call : Call) (v : View) (a : Assignment s) : Outcome :=
  match call.failure with
  | some reason => .failed reason
  | none => .returned (BitVec.ofNat 64 (HaleMemory.readLE call.after (destination a v) 8))

def Substitute (p : Program s) (reports : List (Comparison p)) : Prop :=
  ∀ v m (call : Call) (extra : Comparison p → Int × Int), Fits s v →
    (∀ r ∈ reports, Error (p.observed r.field v m) (call.word v r.field)
      (extra r).1 (extra r).2) →
    ∀ r ∈ reports, Error (eval (inputs s (view v) (memory m)) r.reference)
      (call.word v r.field) (r.lo + (extra r).1) (r.hi + (extra r).2)

structure Transfer (p : Program s) (expanded : Expr s.reads.length .word)
    (reports : List (Comparison p)) (complete : Bool) : Prop where
  source : Safe p expanded
  projection : Projected p expanded
  coverage : (reports.map (fun r => r.slot.val) = List.range p.stores.length) ↔ complete = true
  declared : ∀ r ∈ reports, r.Declared
  perWord : ∀ r ∈ reports, r.field.Transfer r.field.value r.reference r.lo r.hi
  device : Substitute p reports
  repeated : ∀ r ∈ reports, ∀ v m n, Fits s v →
    ∀ P c heap loans i, r.field.Placement (view v) P c heap loans i →
    let x : W := eval (inputs s (view v) (memory m)) r.reference
    let y := p.observed r.field v (p.iterate v m n)
    y = p.observed r.field v m ∧ r.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ r.hi
  outcome : ∀ r ∈ reports, ∀ v m, Fits s v →
    let x : W := eval (inputs s (view v) (memory m)) r.reference
    let y := p.observed r.field v m
    r.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ r.hi ∧
    (∀ out i j, Error y out i j → Error x out (r.lo+i) (r.hi+j)) ∧
    (∀ P c heap loans i, r.field.Placement (view v) P c heap loans i →
      Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
      Preserved r.field.inputShape (view v) (memory m) (memory (p.update v m))) ∧
    ∀ P c heap loans i after, Layout r.field.inputShape (view v) P c heap loans i →
      Frame r.field.inputShape (view v) heap (memory m) (memory after) →
      r.lo ≤ x.toInt - (p.observed r.field v after).toInt ∧
      x.toInt - (p.observed r.field v after).toInt ≤ r.hi

theorem compose {reports : List (Comparison p)} {complete : Bool}
    (ok : Safe p expanded) (bytes : Projected p expanded)
    (covers : (reports.map (fun r => r.slot.val) = List.range p.stores.length) ↔ complete = true)
    (declared : ∀ r ∈ reports, r.Declared)
    (bound : ∀ r ∈ reports, r.Bound) : Transfer p expanded reports complete := by
  have perWord : ∀ r ∈ reports, r.field.Transfer r.field.value r.reference r.lo r.hi :=
    fun r hr => Assignment.compose (ok.stores _ (List.get_mem p.stores r.slot)) (bound r hr)
  refine ⟨ok, bytes, covers, declared, perWord, ?_, ?_, ?_⟩
  · intro v m call extra fits required r hr
    have err := required r hr
    rw [bytes.words v m fits r.field (List.get_mem p.stores r.slot)] at err
    obtain ⟨_, _, _, success, _⟩ := (perWord r hr).2.1
    exact success (view v) (memory m) _ _ _ err
  · intro r hr v m n fits P c heap loans i place
    have hit : r.field ∈ p.stores := List.get_mem p.stores r.slot
    have eq := (bytes.repeatInputs v m n fits _ hit _ _ _ _ _ place).2
    simp only [bytes.words v _ fits _ hit, eq]
    exact ⟨trivial, bound r hr _⟩
  intro r hr v m fits
  have hit : r.field ∈ p.stores := List.get_mem p.stores r.slot
  have accuracy := bound r hr (inputs s (view v) (memory m))
  simp only [bytes.words v m fits r.field hit]
  refine ⟨accuracy.1, accuracy.2, ?_, ?_, ?_⟩
  · obtain ⟨_, _, _, success, _⟩ := (perWord r hr).2.1
    exact success (view v) (memory m)
  · intro P c heap loans i placement
    obtain ⟨live, owner, same, _⟩ :=
      ok.preserved _ (LittleEndian.codec v) (memory m) _ hit _ _ _ _ _ placement
    rw [bytes.after v m fits] at same
    exact ⟨live, owner, same⟩
  · intro P c heap loans i after l frame
    have unchanged : inputs s (view v) (memory after) = inputs s (view v) (memory m) :=
      (l.keeps frame).agree (ok.stores _ hit).reads
    rw [bytes.words v after fits _ hit, unchanged]
    exact accuracy

end HaleIR.Buffer.Scatter
