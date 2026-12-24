/- LLVM can remove a saturation guard or exchange the arms of a
   minimum. Discharge only residual equalities of the ordered routine
   checker. Both sides retain their original reads and addresses. -/
namespace HaleWasm.ArrayRange
open HaleTrace HaleTrace.Arrays

private structure Bounds (t : Term) where
  lo : Int
  hi : Int
  valid : ∀ reg c, HaleIR.Range.Between (t.word reg c) lo hi

-- Use exactly the signed, no-overflow rules of the source certificates.
private def bounds : (t : Term) → Option (Bounds t)
  | .lit n =>
    let x := BitVec.ofNat 64 n
    some ⟨x.toInt,x.toInt,fun _ _ => HaleIR.Range.literal x⟩
  | .band a (.lit n) =>
    let m := BitVec.ofNat 64 n
    if h : m.toNat < 2^63 then
      some ⟨0,m.toNat,fun r c => HaleIR.Range.mask (a.word r c) m h⟩
    else none
  | .add a b => do
    let x ← bounds a
    let y ← bounds b
    if h : HaleIR.Range.Safe (x.lo+y.lo) (x.hi+y.hi) then
      return ⟨_,_,fun r c => HaleIR.Range.add (x.valid r c) (y.valid r c) h⟩
    none
  | .sub a b => do
    let x ← bounds a
    let y ← bounds b
    if h : HaleIR.Range.Safe (x.lo-y.hi) (x.hi-y.lo) then
      return ⟨_,_,fun r c => HaleIR.Range.sub (x.valid r c) (y.valid r c) h⟩
    none
  | .mul a b => do
    let x ← bounds a
    let y ← bounds b
    let lo := min (min (x.lo*y.lo) (x.lo*y.hi)) (min (x.hi*y.lo) (x.hi*y.hi))
    let hi := max (max (x.lo*y.lo) (x.lo*y.hi)) (max (x.hi*y.lo) (x.hi*y.hi))
    if h : HaleIR.Range.Safe lo hi then
      return ⟨lo,hi,fun r c => HaleIR.Range.mul (x.valid r c) (y.valid r c)
        lo hi (by unfold lo hi; omega) h⟩
    none
  | .shr a k => do
    let x ← bounds a
    if h : 0 ≤ x.lo ∧ x.hi < 2^63 ∧ k < 64 then
      return ⟨x.lo/2^k,x.hi/2^k,fun r c => HaleIR.Range.shr (x.valid r c) k _ _
        ⟨h.1,h.2.1,Int.le_refl _,Int.le_refl _⟩⟩
    none
  | _ => none

private def cap (n : Nat) (x : Term) : Term :=
  if (bounds x).any (fun r => decide (r.hi ≤ (BitVec.ofNat 64 n).toInt)) then x
  else .pick 8 .lt (.lit n) x (.lit n) x

private theorem cap_word (r c : Nat → HaleTrace.W) (n : Nat) (x : Term) :
    (cap n x).word r c =
      if (BitVec.ofNat 64 n).toInt < (x.word r c).toInt then BitVec.ofNat 64 n else x.word r c := by
  unfold cap
  split
  · rename_i h
    cases e : bounds x with
    | none => simp [e] at h
    | some b =>
      simp [e] at h
      rw [ite_eq_right (Int.not_lt.mpr (Int.le_trans (b.valid r c).2 h))]
  · simp only [Term.word,Term.eval,Rel.test,BitVec.slt_iff_toInt_lt]
    rfl

private def select (x y a b : Term) : Term :=
  match x, y with
  | .shr _ (_+1), .lit 0 => b
  | .lit n, t => if a == .lit n && b == t then cap n t else .pick 8 .lt (.lit n) t a b
  | t, .lit n => if a == t && b == .lit n then cap n t else .pick 8 .lt t (.lit n) a b
  | t, u => .pick 8 .lt t u a b

private theorem min_swap (x y : HaleTrace.W) :
    (if x.toInt < y.toInt then x else y) = (if y.toInt < x.toInt then y else x) := by
  split <;> split <;> first | rfl | (apply BitVec.eq_of_toInt_eq; omega)

private theorem select_word (r c : Nat → HaleTrace.W) (x y a b : Term) :
    (select x y a b).word r c = (Term.pick 8 .lt x y a b).word r c := by
  unfold select
  split
  · simp only [Term.word,Term.eval,Rel.test,BitVec.slt_iff_toInt_lt,
      BitVec.toInt_ushiftRight_of_lt (Nat.succ_pos _)]
    rw [ite_eq_right (by change ¬ (↑(_ : Nat) : Int) < 0; exact Int.not_lt.mpr (Int.natCast_nonneg _))]
  · split
    · rename_i h
      simp only [Bool.and_eq_true,beq_iff_eq] at h
      rw [h.1,h.2,cap_word]
      simp only [Term.word,Term.eval,Rel.test,BitVec.slt_iff_toInt_lt]
      rfl
    · rfl
  · split
    · rename_i h
      simp only [Bool.and_eq_true,beq_iff_eq] at h
      rw [h.1,h.2,cap_word]
      simp only [Term.word,Term.eval,Rel.test,BitVec.slt_iff_toInt_lt]
      exact min_swap _ _
    · rfl
  · rfl

private def reduce : Term → Term
  | .add x y => .add (reduce x) (reduce y)
  | .sub x y => .sub (reduce x) (reduce y)
  | .pick 8 .lt x y a b => select x y (reduce a) (reduce b)
  | t => t

private theorem reduce_word (r c : Nat → HaleTrace.W) (t : Term) : (reduce t).word r c = t.word r c := by
  induction t using reduce.induct <;> rw [reduce]
  all_goals try rw [select_word]
  all_goals first | assumption | simp_all only [Term.word,Term.eval]

-- Adjacent zero-fill shifts compose without reducing the sum modulo
-- the word size. The reader has already masked each Wasm shift count.
private def shift (k : Nat) : Term → Term
  | .shr a i => .shr a (i+k)
  | t => .shr t k

private theorem shift_word (r c : Nat → HaleTrace.W) (k : Nat) (t : Term) :
    (shift k t).word r c = t.word r c >>> k := by
  unfold shift
  split
  · apply BitVec.eq_of_toNat_eq
    simp only [Term.word,Term.eval,BitVec.toNat_ushiftRight,Nat.shiftRight_add]
  · rfl

-- LLVM sometimes combines two centered products, folding both
-- offsets into the high bits of one operand.
private def insert (x : Term) (n : Nat) : Term :=
  .add (.band x (.lit (~~~(BitVec.ofNat 64 n)).toNat)) (.lit n)

private theorem insert_word (r c : Nat → HaleTrace.W) (x : Term) (n : Nat) :
    (insert x n).word r c = x.word r c ||| BitVec.ofNat 64 n := by
  simp only [insert,Term.word,Term.eval,BitVec.ofNat_toNat,BitVec.setWidth_eq]
  rw [BitVec.add_eq_or_of_and_eq_zero _ _ (by rw [BitVec.and_assoc, BitVec.not_and_self]; simp)]
  apply BitVec.eq_of_getLsbD_eq
  intro i h
  simp [h]
  grind

private def scale (x : Term) : Term → Term
  | .add a b => .add (scale x a) (scale x b)
  | .sub a b => .sub (scale x a) (scale x b)
  | y => .mul x y

private theorem scale_word (r c : Nat → HaleTrace.W) (x y : Term) :
    (scale x y).word r c = x.word r c * y.word r c := by
  induction y using scale.induct <;> rw [scale]
  all_goals first | assumption | rfl | simp_all only [Term.word,Term.eval,BitVec.mul_add,BitVec.mul_sub]

private def product (x : Term) : Term → Term
  | .add a b => .add (product x a) (product x b)
  | .sub a b => .sub (product x a) (product x b)
  | y => scale y x

private theorem product_word (r c : Nat → HaleTrace.W) (x y : Term) :
    (product x y).word r c = x.word r c * y.word r c := by
  induction y using product.induct <;> rw [product]
  all_goals first | assumption | (rw [scale_word, BitVec.mul_comm]) | simp_all only [Term.word,Term.eval,BitVec.mul_add,BitVec.mul_sub]

private def expand : Term → Term
  | .add x y => .add (expand x) (expand y)
  | .sub x y => .sub (expand x) (expand y)
  | .mul x y => product (expand x) (expand y)
  | .shr x k => shift k (expand x)
  | .band x y => .band (expand x) y
  | .bor x (.lit n) => insert (expand x) n
  | t => t

private theorem expand_word (r c : Nat → HaleTrace.W) (t : Term) : (expand t).word r c = t.word r c := by
  induction t using expand.induct <;> rw [expand]
  all_goals try first | rw [shift_word] | rw [product_word] | rw [insert_word]
  all_goals first | assumption | rfl | simp_all only [Term.word,Term.eval]

private def accepts : Condition → Bool
  | ⟨_,.equal a b⟩ => settled (reduce a) (reduce b) || settled (expand (reduce a)) (expand (reduce b))
  | _ => false

private theorem proved {cs : List Condition} (ok : cs.all accepts = true) : Holds cs := by
  induction cs with
  | nil => trivial
  | cons p ps ih =>
    simp only [List.all_cons,Bool.and_eq_true] at ok
    refine ⟨?_,ih ok.2⟩
    intro reg c _
    obtain ⟨ts,g⟩ := p
    cases g with
    | equal a b =>
      change a.word reg c = b.word reg c
      rw [← reduce_word reg c a, ← reduce_word reg c b]
      have h := ok.1
      simp only [accepts,Bool.or_eq_true] at h
      rcases h with h | h
      · exact settled_word h
      · rw [← expand_word reg c (reduce a), ← expand_word reg c (reduce b)]
        exact settled_word h
    | _ => simp [accepts] at ok

def verified {s : HaleIR.Buffer.Shape} (quiet : List Int) (regs : List Nat)
    (r : HaleIR.Buffer.Source.Routine s) (t : Tree) : Bool :=
  (carries quiet regs r t).any (fun cs => cs.all accepts)

theorem sound {s : HaleIR.Buffer.Shape} {quiet : List Int} {regs : List Nat}
    {r : HaleIR.Buffer.Source.Routine s} {t : Tree}
    (h : verified quiet regs r t = true) (sp : Nat) : Carries quiet sp regs r t := by
  cases e : carries quiet regs r t with
  | none => simp [verified,e] at h
  | some cs => exact carried e (proved (by simpa [verified,e] using h)) sp

end HaleWasm.ArrayRange
