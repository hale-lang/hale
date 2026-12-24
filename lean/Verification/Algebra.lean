/- Reflected ring normalization, ideal cancellation and stratified
   no-overflow signed arithmetic over 64-bit wrapping words. -/
namespace HaleIR.Algebra

abbrev W := BitVec 64

/-! ### Commutative ring normalization over `BitVec 64` -/

inductive RingExpr where
  | var (i : Nat)
  | lit (k : W)
  | neg (a : RingExpr)
  | add (a b : RingExpr)
  | sub (a b : RingExpr)
  | mul (a b : RingExpr)
deriving Repr, DecidableEq

def RingExpr.denote (env : List W) : RingExpr → W
  | .var i => env.getD i 0
  | .lit k => k
  | .neg a => - a.denote env
  | .add a b => a.denote env + b.denote env
  | .sub a b => a.denote env - b.denote env
  | .mul a b => a.denote env * b.denote env

abbrev Monomial := List Nat
abbrev Poly := List (Monomial × W)

def Monomial.denote (env : List W) : Monomial → W
  | [] => 1
  | i :: rest => env.getD i 0 * denote env rest

def Monomial.insertVar (x : Nat) : Monomial → Monomial
  | [] => [x]
  | y :: ys =>
    if x ≤ y then x :: y :: ys
    else y :: insertVar x ys

theorem Monomial.insertVar_denote (env : List W) (x : Nat) :
    ∀ (ys : Monomial), denote env (insertVar x ys) = env.getD x 0 * denote env ys
  | [] => by simp [insertVar, denote]
  | y :: ys => by
    unfold insertVar
    split
    · simp only [denote]
    · simp only [denote, insertVar_denote env x ys]
      grind

def Monomial.merge : Monomial → Monomial → Monomial
  | [], ys => ys
  | x :: xs, ys => insertVar x (merge xs ys)

theorem Monomial.merge_denote (env : List W) :
    ∀ (xs ys : Monomial), denote env (merge xs ys) = denote env xs * denote env ys
  | [], ys => by simp [merge, denote]
  | x :: xs, ys => by
    simp only [merge, insertVar_denote, merge_denote env xs ys, denote]
    grind

def Monomial.cmp : Monomial → Monomial → Ordering
  | [], [] => .eq
  | [], _ :: _ => .lt
  | _ :: _, [] => .gt
  | x :: xs, y :: ys =>
    match compare x y with
    | .eq => cmp xs ys
    | o => o

theorem Monomial.cmp_eq : ∀ {m1 m2 : Monomial}, cmp m1 m2 = .eq → m1 = m2
  | [], [], _ => rfl
  | x :: xs, y :: ys, h => by
    unfold cmp at h
    cases hxy : compare x y <;> rw [hxy] at h <;> try contradiction
    have hx : x = y := Nat.compare_eq_eq.mp hxy
    subst hx
    exact congrArg (x :: ·) (cmp_eq h)

def Poly.denote (env : List W) : Poly → W
  | [] => 0
  | (m, c) :: rest => c * Monomial.denote env m + denote env rest

def Poly.insertTerm (m1 : Monomial) (c1 : W) : Poly → Poly
  | [] => if c1 == 0 then [] else [(m1, c1)]
  | (m2, c2) :: q =>
    match Monomial.cmp m1 m2 with
    | .lt => if c1 == 0 then (m2, c2) :: q else (m1, c1) :: (m2, c2) :: q
    | .gt => (m2, c2) :: insertTerm m1 c1 q
    | .eq =>
      let c := c1 + c2
      if c == 0 then q else (m1, c) :: q

theorem Poly.insertTerm_denote (env : List W) (m1 : Monomial) (c1 : W) :
    ∀ (q : Poly), denote env (insertTerm m1 c1 q) = c1 * Monomial.denote env m1 + denote env q
  | [] => by
    unfold insertTerm
    by_cases hc : (c1 == 0) = true
    · simp only [hc, ↓reduceIte, denote]
      have hz : c1 = 0 := eq_of_beq hc
      subst hz; grind
    · simp only [hc, Bool.false_eq_true, ↓reduceIte, denote]
  | (m2, c2) :: q => by
    unfold insertTerm
    split
    · by_cases hc : (c1 == 0) = true
      · simp only [hc, ↓reduceIte, denote]
        have hz : c1 = 0 := eq_of_beq hc
        subst hz; grind
      · simp only [hc, Bool.false_eq_true, ↓reduceIte, denote]
    · simp only [denote, insertTerm_denote env m1 c1 q]; grind
    · rename_i heq
      have hm : m1 = m2 := Monomial.cmp_eq heq
      subst hm
      dsimp only
      by_cases hc : (c1 + c2 == 0) = true
      · simp only [hc, ↓reduceIte, denote]
        have hz : c1 + c2 = 0 := eq_of_beq hc
        grind
      · simp only [hc, Bool.false_eq_true, ↓reduceIte, denote]; grind

def Poly.add : Poly → Poly → Poly
  | [], q => q
  | (m1, c1) :: p, q => insertTerm m1 c1 (add p q)

theorem Poly.add_denote (env : List W) :
    ∀ (p q : Poly), denote env (add p q) = denote env p + denote env q
  | [], q => by simp [add, denote]
  | (m1, c1) :: p, q => by
    simp only [add, insertTerm_denote, add_denote env p q, denote]
    grind

def Poly.single (m : Monomial) (c : W) : Poly :=
  if c == 0 then [] else [(m, c)]

theorem Poly.single_denote (env : List W) (m : Monomial) (c : W) :
    denote env (single m c) = c * Monomial.denote env m := by
  unfold single
  by_cases hc : (c == 0) = true
  · simp only [hc, ↓reduceIte, denote]
    have hz : c = 0 := eq_of_beq hc
    subst hz
    grind
  · simp only [hc, Bool.false_eq_true, ↓reduceIte, denote]
    grind

def Poly.neg : Poly → Poly
  | [] => []
  | (m, c) :: rest => add (single m (-c)) (neg rest)

theorem Poly.neg_denote (env : List W) :
    ∀ (p : Poly), denote env (neg p) = - denote env p
  | [] => by simp [neg, denote]
  | (m, c) :: rest => by
    simp only [neg, add_denote, single_denote, neg_denote env rest, denote]
    grind

def Poly.mulTerm (m : Monomial) (c : W) : Poly → Poly
  | [] => []
  | (m', c') :: rest => add (single (Monomial.merge m m') (c * c')) (mulTerm m c rest)

theorem Poly.mulTerm_denote (env : List W) (m : Monomial) (c : W) :
    ∀ (p : Poly), denote env (mulTerm m c p) = (c * Monomial.denote env m) * denote env p
  | [] => by simp [mulTerm, denote]
  | (m', c') :: rest => by
    simp only [mulTerm, add_denote, single_denote, Monomial.merge_denote,
               mulTerm_denote env m c rest, denote]
    rw [BitVec.mul_add]
    congr 1
    rw [BitVec.mul_assoc c c',
        ← BitVec.mul_assoc c' (Monomial.denote env m),
        BitVec.mul_comm c' (Monomial.denote env m),
        BitVec.mul_assoc (Monomial.denote env m),
        ← BitVec.mul_assoc c]

def Poly.mul : Poly → Poly → Poly
  | [], _ => []
  | (m, c) :: rest, q => add (mulTerm m c q) (mul rest q)

theorem Poly.mul_denote (env : List W) :
    ∀ (p q : Poly), denote env (mul p q) = denote env p * denote env q
  | [], q => by simp [mul, denote]
  | (m, c) :: rest, q => by
    simp only [mul, add_denote, mulTerm_denote, mul_denote env rest q, denote, BitVec.add_mul]

def RingExpr.norm : RingExpr → Poly
  | .var i => Poly.single [i] 1
  | .lit k => Poly.single [] k
  | .neg a => Poly.neg (norm a)
  | .add a b => Poly.add (norm a) (norm b)
  | .sub a b => Poly.add (norm a) (Poly.neg (norm b))
  | .mul a b => Poly.mul (norm a) (norm b)

theorem RingExpr.norm_denote (env : List W) :
    ∀ (e : RingExpr), Poly.denote env (norm e) = denote env e
  | .var i => by simp [norm, Poly.single_denote, Monomial.denote, denote]
  | .lit k => by simp [norm, Poly.single_denote, Monomial.denote, denote]
  | .neg a => by simp [norm, Poly.neg_denote, norm_denote env a, denote]
  | .add a b => by simp [norm, Poly.add_denote, norm_denote env a, norm_denote env b, denote]
  | .sub a b => by
    simp only [norm, Poly.add_denote, Poly.neg_denote, norm_denote env a, norm_denote env b, denote]
    grind
  | .mul a b => by simp [norm, Poly.mul_denote, norm_denote env a, norm_denote env b, denote]

theorem eq_of_norm (env : List W) (a b : RingExpr)
    (h : (RingExpr.norm a == RingExpr.norm b) = true) :
    a.denote env = b.denote env := by
  have heq : RingExpr.norm a = RingExpr.norm b := eq_of_beq h
  rw [← RingExpr.norm_denote env a, ← RingExpr.norm_denote env b, heq]

def RingHypsHold (env : List W) : List (RingExpr × (RingExpr × RingExpr)) → Prop
  | [] => True
  | (_, (u, v)) :: rest => u.denote env = v.denote env ∧ RingHypsHold env rest

def idealSum : List (RingExpr × (RingExpr × RingExpr)) → RingExpr
  | [] => .lit 0
  | (q, (u, v)) :: rest => .add (.mul q (.sub u v)) (idealSum rest)

theorem idealSum_zero (env : List W) :
    ∀ (pairs : List (RingExpr × (RingExpr × RingExpr))),
      RingHypsHold env pairs → (idealSum pairs).denote env = 0
  | [], _ => rfl
  | (q, (u, v)) :: rest, ⟨huv, hrest⟩ => by
    simp only [idealSum, RingExpr.denote, idealSum_zero env rest hrest, huv]
    grind

theorem eq_of_ideal (env : List W) (a b : RingExpr)
    (pairs : List (RingExpr × (RingExpr × RingExpr)))
    (hhyps : RingHypsHold env pairs)
    (hcert : (RingExpr.norm (.sub a b) == RingExpr.norm (idealSum pairs)) = true) :
    a.denote env = b.denote env := by
  have hd : (RingExpr.sub a b).denote env = (idealSum pairs).denote env :=
    eq_of_norm env (.sub a b) (idealSum pairs) hcert
  rw [idealSum_zero env pairs hhyps] at hd
  simp only [RingExpr.denote] at hd
  grind

theorem ne_of_ideal_const (env : List W) (a b : RingExpr) (k : W)
    (pairs : List (RingExpr × (RingExpr × RingExpr)))
    (hhyps : RingHypsHold env pairs)
    (hk : (k != 0) = true)
    (hcert : (RingExpr.norm (.sub (.sub a b) (.lit k)) == RingExpr.norm (idealSum pairs)) = true) :
    a.denote env ≠ b.denote env := by
  intro hab
  have hd : (RingExpr.sub (.sub a b) (.lit k)).denote env = (idealSum pairs).denote env :=
    eq_of_norm env (.sub (.sub a b) (.lit k)) (idealSum pairs) hcert
  rw [idealSum_zero env pairs hhyps] at hd
  simp only [RingExpr.denote, hab] at hd
  have hkz : k = 0 := by grind
  subst hkz
  simp at hk

theorem false_of_ideal_const (env : List W) (a b : RingExpr) (k : W)
    (pairs : List (RingExpr × (RingExpr × RingExpr)))
    (hab : a.denote env = b.denote env)
    (hhyps : RingHypsHold env pairs)
    (hk : (k != 0) = true)
    (hcert : (RingExpr.norm (.sub (.sub a b) (.lit k)) == RingExpr.norm (idealSum pairs)) = true) :
    False :=
  ne_of_ideal_const env a b k pairs hhyps hk hcert hab

/-! ### Reflected integer linear certificates (Farkas / Chvátal-Gomory DAG) -/

structure LinIneq where
  coeffs : List (Nat × Int)
  const  : Int
deriving Repr, DecidableEq

def LinIneq.evalTerms (zenv : List Int) : List (Nat × Int) → Int
  | [] => 0
  | (i, c) :: rest => c * zenv.getD i 0 + evalTerms zenv rest

def LinIneq.eval (zenv : List Int) (l : LinIneq) : Int :=
  LinIneq.evalTerms zenv l.coeffs + l.const

def LinIneq.Holds (zenv : List Int) (l : LinIneq) : Prop :=
  0 ≤ l.eval zenv

def LinIneq.insertTerm (i : Nat) (a : Int) : List (Nat × Int) → List (Nat × Int)
  | [] => if a == 0 then [] else [(i, a)]
  | (j, b) :: ys =>
    match compare i j with
    | .lt => if a == 0 then (j, b) :: ys else (i, a) :: (j, b) :: ys
    | .gt => (j, b) :: insertTerm i a ys
    | .eq =>
      let c := a + b
      if c == 0 then ys else (i, c) :: ys

theorem LinIneq.insertTerm_eval (zenv : List Int) (i : Nat) (a : Int) :
    ∀ (ys : List (Nat × Int)),
      evalTerms zenv (insertTerm i a ys) = a * zenv.getD i 0 + evalTerms zenv ys
  | [] => by
    unfold insertTerm
    by_cases ha : (a == 0) = true
    · simp only [ha, ↓reduceIte, evalTerms]
      have hz : a = 0 := eq_of_beq ha
      subst hz; omega
    · simp only [ha, Bool.false_eq_true, ↓reduceIte, evalTerms]
  | (j, b) :: ys => by
    unfold insertTerm
    split
    · by_cases ha : (a == 0) = true
      · simp only [ha, ↓reduceIte, evalTerms]
        have hz : a = 0 := eq_of_beq ha
        subst hz; omega
      · simp only [ha, Bool.false_eq_true, ↓reduceIte, evalTerms]
    · simp only [evalTerms, insertTerm_eval zenv i a ys]; omega
    · rename_i heq
      have hij : i = j := Nat.compare_eq_eq.mp heq
      subst hij
      dsimp only
      by_cases hc : (a + b == 0) = true
      · simp only [hc, ↓reduceIte, evalTerms]
        have hz : a + b = 0 := eq_of_beq hc
        have hsum : a * zenv.getD i 0 + b * zenv.getD i 0 = 0 := by
          rw [← Int.add_mul, hz, Int.zero_mul]
        omega
      · simp only [hc, Bool.false_eq_true, ↓reduceIte, evalTerms, Int.add_mul]
        omega

def LinIneq.addTerms : List (Nat × Int) → List (Nat × Int) → List (Nat × Int)
  | [], ys => ys
  | (i, a) :: xs, ys => insertTerm i a (addTerms xs ys)

theorem LinIneq.addTerms_eval (zenv : List Int) :
    ∀ (xs ys : List (Nat × Int)),
      evalTerms zenv (addTerms xs ys) = evalTerms zenv xs + evalTerms zenv ys
  | [], ys => by simp [addTerms, evalTerms]
  | (i, a) :: xs, ys => by
    simp only [addTerms, insertTerm_eval, addTerms_eval zenv xs ys, evalTerms]
    omega

def LinIneq.scaleTerms (k : Int) : List (Nat × Int) → List (Nat × Int)
  | [] => []
  | (i, c) :: rest =>
    let sc := k * c
    if sc == 0 then scaleTerms k rest else (i, sc) :: scaleTerms k rest

theorem LinIneq.scaleTerms_eval (zenv : List Int) (k : Int) :
    ∀ (xs : List (Nat × Int)),
      evalTerms zenv (scaleTerms k xs) = k * evalTerms zenv xs
  | [] => by simp [scaleTerms, evalTerms]
  | (i, c) :: rest => by
    unfold scaleTerms
    dsimp only
    by_cases hsc : (k * c == 0) = true
    · simp only [hsc, ↓reduceIte, scaleTerms_eval zenv k rest]
      have hz : k * c = 0 := eq_of_beq hsc
      simp only [evalTerms, Int.mul_add, ← Int.mul_assoc, hz, Int.zero_mul, Int.zero_add]
    · simp only [hsc, Bool.false_eq_true, ↓reduceIte, evalTerms, scaleTerms_eval zenv k rest,
                 Int.mul_add, Int.mul_assoc]

def LinIneq.combine (a : LinIneq) (sa : Nat) (b : LinIneq) (sb : Nat) : LinIneq :=
  { coeffs := addTerms (scaleTerms (Int.ofNat sa) a.coeffs) (scaleTerms (Int.ofNat sb) b.coeffs)
    const := Int.ofNat sa * a.const + Int.ofNat sb * b.const }

theorem LinIneq.combine_holds (zenv : List Int) (a : LinIneq) (sa : Nat) (b : LinIneq) (sb : Nat)
    (ha : a.Holds zenv) (hb : b.Holds zenv) : (combine a sa b sb).Holds zenv := by
  unfold Holds eval combine at *
  simp only [addTerms_eval, scaleTerms_eval]
  have h1 : 0 ≤ Int.ofNat sa * (evalTerms zenv a.coeffs + a.const) :=
    Int.mul_nonneg (Int.natCast_nonneg sa) ha
  have h2 : 0 ≤ Int.ofNat sb * (evalTerms zenv b.coeffs + b.const) :=
    Int.mul_nonneg (Int.natCast_nonneg sb) hb
  rw [Int.mul_add] at h1 h2
  omega

def LinIneq.divTerms (d : Int) : List (Nat × Int) → Option (List (Nat × Int))
  | [] => some []
  | (i, c) :: rest =>
    if c % d == 0 then
      match divTerms d rest with
      | some tail => some ((i, c / d) :: tail)
      | none => none
    else none

theorem LinIneq.divTerms_eval (zenv : List Int) (d : Int) :
    ∀ (xs ys : List (Nat × Int)),
      divTerms d xs = some ys → evalTerms zenv xs = d * evalTerms zenv ys
  | [], _, h => by
    simp only [divTerms, Option.some.injEq] at h
    subst h
    simp [evalTerms]
  | (i, c) :: rest, ys, h => by
    unfold divTerms at h
    by_cases hmod : (c % d == 0) = true
    · simp only [hmod, ↓reduceIte] at h
      cases hrest : divTerms d rest with
      | none => rw [hrest] at h; simp at h
      | some tail =>
        rw [hrest] at h
        simp only [Option.some.injEq] at h
        subst h
        have hrem : c % d = 0 := eq_of_beq hmod
        have hdiv : d * (c / d) = c := by
          have := Int.mul_ediv_add_emod c d
          omega
        simp only [evalTerms, divTerms_eval zenv d rest tail hrest,
                   Int.mul_add, ← Int.mul_assoc, hdiv]
    · simp only [hmod, Bool.false_eq_true, ↓reduceIte] at h
      simp at h

def LinIneq.divide (a : LinIneq) (d : Nat) : Option LinIneq :=
  if d == 0 then none
  else
    match divTerms (Int.ofNat d) a.coeffs with
    | some q => some { coeffs := q, const := a.const / Int.ofNat d }
    | none => none

theorem LinIneq.divide_holds (zenv : List Int) (a out : LinIneq) (d : Nat)
    (ha : a.Holds zenv) (hd : divide a d = some out) : out.Holds zenv := by
  unfold divide at hd
  by_cases hdz : (d == 0) = true
  · simp only [hdz, ↓reduceIte] at hd; simp at hd
  · simp only [hdz, Bool.false_eq_true, ↓reduceIte] at hd
    have hpos : (0 : Int) < Int.ofNat d := by
      have : d ≠ 0 := by intro h0; subst h0; simp at hdz
      simp only [Int.ofNat_eq_natCast]
      omega
    cases hdt : divTerms (Int.ofNat d) a.coeffs with
    | none => rw [hdt] at hd; simp at hd
    | some q =>
      rw [hdt] at hd
      simp only [Option.some.injEq] at hd
      subst hd
      unfold Holds eval at *
      dsimp only
      have hev := divTerms_eval zenv (Int.ofNat d) a.coeffs q hdt
      rw [hev] at ha
      have hdecomp := Int.mul_ediv_add_emod a.const (Int.ofNat d)
      have hmod_lt : a.const % Int.ofNat d < Int.ofNat d :=
        Int.emod_lt_of_pos a.const hpos
      have hprod : -Int.ofNat d < Int.ofNat d * (evalTerms zenv q + a.const / Int.ofNat d) := by
        rw [Int.mul_add]
        omega
      by_cases hneg : evalTerms zenv q + a.const / Int.ofNat d < 0
      · have hle : evalTerms zenv q + a.const / Int.ofNat d ≤ -1 := by omega
        have hm : Int.ofNat d * (evalTerms zenv q + a.const / Int.ofNat d) ≤ Int.ofNat d * (-1) :=
          Int.mul_le_mul_of_nonneg_left hle (by omega)
        omega
      · omega

def LinIneq.weaken (a : LinIneq) (slack : Nat) : LinIneq :=
  { coeffs := a.coeffs, const := a.const + Int.ofNat slack }

theorem LinIneq.weaken_holds (zenv : List Int) (a : LinIneq) (slack : Nat)
    (ha : a.Holds zenv) : (weaken a slack).Holds zenv := by
  unfold Holds eval weaken at *
  dsimp only
  simp only [Int.ofNat_eq_natCast]
  omega

inductive LinStep where
  | hyp (idx : Nat)
  | combine (left : Nat) (scaleLeft : Nat) (right : Nat) (scaleRight : Nat)
  | divide (step : Nat) (divisor : Nat)
  | weaken (step : Nat) (slack : Nat)
deriving Repr, DecidableEq

def LinHypsHold (zenv : List Int) : List LinIneq → Prop
  | [] => True
  | l :: rest => l.Holds zenv ∧ LinHypsHold zenv rest

theorem LinHypsHold.get? {zenv : List Int} :
    ∀ {hyps : List LinIneq} {idx : Nat} {l : LinIneq},
      LinHypsHold zenv hyps → hyps[idx]? = some l → l.Holds zenv
  | [], _, _, _, h => by simp at h
  | h0 :: _, 0, _, ⟨hh0, _⟩, heq => by
    simp only [List.getElem?_cons_zero, Option.some.injEq] at heq
    subst heq
    exact hh0
  | _ :: rest, idx + 1, _, ⟨_, hrest⟩, heq => by
    simp only [List.getElem?_cons_succ] at heq
    exact get? hrest heq

def evalLinStep (hyps : List LinIneq) (acc : List LinIneq) : LinStep → Option LinIneq
  | .hyp idx => hyps[idx]?
  | .combine l sl r sr =>
    match acc[l]?, acc[r]? with
    | some a, some b => some (LinIneq.combine a sl b sr)
    | _, _ => none
  | .divide s d =>
    match acc[s]? with
    | some a => LinIneq.divide a d
    | none => none
  | .weaken s slack =>
    match acc[s]? with
    | some a => some (LinIneq.weaken a slack)
    | none => none

theorem evalLinStep_holds (zenv : List Int) (hyps acc : List LinIneq) (step : LinStep) (out : LinIneq)
    (hhyps : LinHypsHold zenv hyps) (hacc : LinHypsHold zenv acc)
    (hev : evalLinStep hyps acc step = some out) : out.Holds zenv := by
  cases step with
  | hyp idx =>
    exact LinHypsHold.get? hhyps hev
  | combine l sl r sr =>
    simp only [evalLinStep] at hev
    cases hl : acc[l]? with
    | none => simp [hl] at hev
    | some a =>
      cases hr : acc[r]? with
      | none => simp [hl, hr] at hev
      | some b =>
        simp only [hl, hr, Option.some.injEq] at hev
        subst hev
        exact LinIneq.combine_holds zenv a sl b sr
          (LinHypsHold.get? hacc hl) (LinHypsHold.get? hacc hr)
  | divide s d =>
    simp only [evalLinStep] at hev
    cases hs : acc[s]? with
    | none => simp [hs] at hev
    | some a =>
      simp only [hs] at hev
      exact LinIneq.divide_holds zenv a out d (LinHypsHold.get? hacc hs) hev
  | weaken s slack =>
    simp only [evalLinStep] at hev
    cases hs : acc[s]? with
    | none => simp [hs] at hev
    | some a =>
      simp only [hs, Option.some.injEq] at hev
      subst hev
      exact LinIneq.weaken_holds zenv a slack (LinHypsHold.get? hacc hs)

theorem LinHypsHold.append_one {zenv : List Int} :
    ∀ {xs : List LinIneq} {y : LinIneq},
      LinHypsHold zenv xs → y.Holds zenv → LinHypsHold zenv (xs ++ [y])
  | [], _, _, hy => ⟨hy, True.intro⟩
  | _ :: _, _, ⟨hx, hrest⟩, hy => ⟨hx, append_one hrest hy⟩

def runLinSteps (hyps : List LinIneq) (acc : List LinIneq) : List LinStep → Option (List LinIneq)
  | [] => some acc
  | s :: rest =>
    match evalLinStep hyps acc s with
    | some out => runLinSteps hyps (acc ++ [out]) rest
    | none => none

theorem runLinSteps_holds (zenv : List Int) (hyps : List LinIneq) :
    ∀ (steps : List LinStep) (acc final : List LinIneq),
      LinHypsHold zenv hyps → LinHypsHold zenv acc →
      runLinSteps hyps acc steps = some final → LinHypsHold zenv final
  | [], acc, final, _, hacc, h => by
    simp only [runLinSteps, Option.some.injEq] at h
    subst h
    exact hacc
  | s :: rest, acc, final, hhyps, hacc, h => by
    unfold runLinSteps at h
    cases hs : evalLinStep hyps acc s with
    | none => rw [hs] at h; simp at h
    | some out =>
      rw [hs] at h
      have hout := evalLinStep_holds zenv hyps acc s out hhyps hacc hs
      exact runLinSteps_holds zenv hyps rest (acc ++ [out]) final
        hhyps (LinHypsHold.append_one hacc hout) h

def checkLinAt (hyps : List LinIneq) (steps : List LinStep) (idx : Nat) (target : LinIneq) : Bool :=
  match runLinSteps hyps [] steps with
  | some final =>
    match final[idx]? with
    | some got => got == target
    | none => false
  | none => false

theorem checkLinAt_sound (zenv : List Int) (hyps : List LinIneq) (steps : List LinStep)
    (idx : Nat) (target : LinIneq)
    (hhyps : LinHypsHold zenv hyps)
    (hcheck : checkLinAt hyps steps idx target = true) :
    target.Holds zenv := by
  unfold checkLinAt at hcheck
  cases hrun : runLinSteps hyps [] steps with
  | none => simp [hrun] at hcheck
  | some final =>
    simp only [hrun] at hcheck
    cases hget : final[idx]? with
    | none => simp [hget] at hcheck
    | some got =>
      simp only [hget] at hcheck
      have heq : got = target := eq_of_beq hcheck
      subst heq
      have hfinal := runLinSteps_holds zenv hyps steps [] final hhyps True.intro hrun
      exact LinHypsHold.get? hfinal hget

/-! ### Stratified `SignedFits` and guarded word-to-integer rules -/

def SignedFits (w : W) (z : Int) : Prop := w.toInt = z

private theorem bmod_64_of_bounds {z : Int}
    (hlo : -9223372036854775808 ≤ z) (hhi : z ≤ 9223372036854775807) :
    z.bmod (2 ^ 64) = z :=
  Int.bmod_eq_of_le (by omega) (by omega)

theorem SignedFits.input (w : W) : SignedFits w w.toInt := rfl

theorem SignedFits.inputLower (w : W) : 0 ≤ 1 * w.toInt + 0 + 9223372036854775808 := by
  have := BitVec.toInt_le (x := w)
  have := BitVec.le_toInt (x := w)
  omega

theorem SignedFits.inputUpper (w : W) : 0 ≤ (-1) * w.toInt + 0 + 9223372036854775807 := by
  have := BitVec.toInt_lt (x := w)
  omega

theorem SignedFits.lit (w : W) (z : Int) (h : (w.toInt == z) = true) : SignedFits w z :=
  eq_of_beq h

theorem SignedFits.rewrite {w1 w2 : W} {z : Int}
    (heq : w1 = w2) (hs : SignedFits w2 z) : SignedFits w1 z := by
  rw [heq]; exact hs

theorem SignedFits.add {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy)
    (hlo : 0 ≤ zx + zy + 9223372036854775808)
    (hhi : 0 ≤ 9223372036854775807 - zx - zy) :
    SignedFits (wx + wy) (zx + zy) := by
  unfold SignedFits at *
  rw [BitVec.toInt_add, hx, hy]
  exact bmod_64_of_bounds (by omega) (by omega)

theorem SignedFits.sub {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy)
    (hlo : 0 ≤ zx - zy + 9223372036854775808)
    (hhi : 0 ≤ 9223372036854775807 - zx + zy) :
    SignedFits (wx - wy) (zx - zy) := by
  unfold SignedFits at *
  rw [BitVec.toInt_sub, hx, hy]
  exact bmod_64_of_bounds (by omega) (by omega)

theorem SignedFits.neg {wx : W} {zx : Int}
    (hx : SignedFits wx zx)
    (hhi : 0 ≤ 9223372036854775807 + zx) :
    SignedFits (-wx) (-zx) := by
  unfold SignedFits at *
  have hbound : zx ≤ 9223372036854775807 := by
    have := BitVec.toInt_lt (x := wx)
    omega
  rw [BitVec.toInt_neg_of_ne_intMin]
  · omega
  · intro hmin
    have : wx.toInt = -9223372036854775808 := by
      rw [hmin]; decide
    omega

theorem SignedFits.scaleLeft {kw wx : W} {kz zx : Int}
    (hk : (kw.toInt == kz) = true) (hx : SignedFits wx zx)
    (hlo : 0 ≤ kz * zx + 9223372036854775808)
    (hhi : 0 ≤ 9223372036854775807 - kz * zx) :
    SignedFits (kw * wx) (kz * zx) := by
  unfold SignedFits at *
  have hkeq : kw.toInt = kz := eq_of_beq hk
  rw [BitVec.toInt_mul, hkeq, hx]
  exact bmod_64_of_bounds (by omega) (by omega)

theorem SignedFits.scaleRight {wx kw : W} {zx kz : Int}
    (hx : SignedFits wx zx) (hk : (kw.toInt == kz) = true)
    (hlo : 0 ≤ kz * zx + 9223372036854775808)
    (hhi : 0 ≤ 9223372036854775807 - kz * zx) :
    SignedFits (wx * kw) (kz * zx) := by
  rw [BitVec.mul_comm]
  exact scaleLeft hk hx hlo hhi

theorem SignedFits.square {wx wy : W} {zx m : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zx)
    (hm : (0 ≤ m && m ≤ 3037000499) = true)
    (hlo : 0 ≤ zx + m) (hhi : 0 ≤ m - zx) :
    SignedFits (wx * wy) (zx * zx) ∧ 0 ≤ zx * zx ∧ 0 ≤ m * m - zx * zx := by
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hm
  have hnn : 0 ≤ zx * zx := by
    by_cases h : 0 ≤ zx
    · exact Int.mul_nonneg h h
    · have hneg : 0 ≤ -zx := by omega
      have : (-zx) * (-zx) = zx * zx := by
        rw [Int.neg_mul, Int.mul_neg, Int.neg_neg]
      rw [← this]
      exact Int.mul_nonneg hneg hneg
  have hub : zx * zx ≤ m * m := by
    by_cases h : 0 ≤ zx
    · have h1 : zx * zx ≤ zx * m := Int.mul_le_mul_of_nonneg_left (by omega) h
      have h2 : zx * m ≤ m * m := Int.mul_le_mul_of_nonneg_right (by omega) hm.1
      omega
    · have hneg : 0 ≤ -zx := by omega
      have hle : -zx ≤ m := by omega
      have h1 : (-zx) * (-zx) ≤ (-zx) * m := Int.mul_le_mul_of_nonneg_left hle hneg
      have h2 : (-zx) * m ≤ m * m := Int.mul_le_mul_of_nonneg_right hle hm.1
      have : (-zx) * (-zx) = zx * zx := by
        rw [Int.neg_mul, Int.mul_neg, Int.neg_neg]
      omega
  have hmax : m * m ≤ 9223372036854775807 := by
    have : m * m ≤ 3037000499 * 3037000499 := by
      have h1 : m * m ≤ m * 3037000499 := Int.mul_le_mul_of_nonneg_left hm.2 hm.1
      have h2 : m * 3037000499 ≤ 3037000499 * 3037000499 :=
        Int.mul_le_mul_of_nonneg_right hm.2 (by omega)
      omega
    omega
  refine ⟨?_, hnn, by omega⟩
  unfold SignedFits at *
  rw [BitVec.toInt_mul, hx, hy]
  exact bmod_64_of_bounds (by omega) (by omega)

def checkMulCorners (lx ux ly uy pmin pmax : Int) : Bool :=
  lx ≤ ux && ly ≤ uy &&
  -9223372036854775808 ≤ pmin && pmax ≤ 9223372036854775807 &&
  pmin ≤ lx * ly && pmin ≤ lx * uy && pmin ≤ ux * ly && pmin ≤ ux * uy &&
  lx * ly ≤ pmax && lx * uy ≤ pmax && ux * ly ≤ pmax && ux * uy ≤ pmax

private theorem mul_between_endpoints {a b l u : Int} (hl : l ≤ a) (hu : a ≤ u) :
    min (l * b) (u * b) ≤ a * b ∧ a * b ≤ max (l * b) (u * b) := by
  by_cases hb : 0 ≤ b
  · have h1 : l * b ≤ a * b := Int.mul_le_mul_of_nonneg_right hl hb
    have h2 : a * b ≤ u * b := Int.mul_le_mul_of_nonneg_right hu hb
    refine ⟨?_, ?_⟩
    · exact Int.le_trans (Int.min_le_left _ _) h1
    · exact Int.le_trans h2 (Int.le_max_right _ _)
  · have hnb : 0 ≤ -b := by omega
    have h1 : a * (-b) ≤ u * (-b) := Int.mul_le_mul_of_nonneg_right hu hnb
    have h2 : l * (-b) ≤ a * (-b) := Int.mul_le_mul_of_nonneg_right hl hnb
    rw [Int.mul_neg, Int.mul_neg] at h1 h2
    refine ⟨?_, ?_⟩
    · exact Int.le_trans (Int.min_le_right _ _) (by omega)
    · exact Int.le_trans (by omega) (Int.le_max_left _ _)

theorem SignedFits.mulBounded {wx wy : W} {zx zy lx ux ly uy pmin pmax : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy)
    (hlx : 0 ≤ zx - lx) (hux : 0 ≤ ux - zx)
    (hly : 0 ≤ zy - ly) (huy : 0 ≤ uy - zy)
    (hc : checkMulCorners lx ux ly uy pmin pmax = true) :
    SignedFits (wx * wy) (zx * zy) ∧ 0 ≤ zx * zy - pmin ∧ 0 ≤ pmax - zx * zy := by
  unfold checkMulCorners at hc
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hc
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨_, _⟩, hpmin⟩, hpmax⟩, c1⟩, c2⟩, c3⟩, c4⟩, d1⟩, d2⟩, d3⟩, d4⟩ := hc
  have ⟨hx_lo, hx_hi⟩ := mul_between_endpoints (a := zx) (b := zy) (l := lx) (u := ux) (by omega) (by omega)
  have ⟨hl_lo, hl_hi⟩ := mul_between_endpoints (a := zy) (b := lx) (l := ly) (u := uy) (by omega) (by omega)
  have ⟨hu_lo, hu_hi⟩ := mul_between_endpoints (a := zy) (b := ux) (l := ly) (u := uy) (by omega) (by omega)
  rw [Int.mul_comm ly lx, Int.mul_comm uy lx, Int.mul_comm zy lx] at hl_lo hl_hi
  rw [Int.mul_comm ly ux, Int.mul_comm uy ux, Int.mul_comm zy ux] at hu_lo hu_hi
  have hprod_lo : pmin ≤ zx * zy := by
    have : pmin ≤ min (lx * zy) (ux * zy) := by
      apply Int.le_min.mpr
      exact ⟨Int.le_trans (Int.le_min.mpr ⟨c1, c2⟩) hl_lo,
             Int.le_trans (Int.le_min.mpr ⟨c3, c4⟩) hu_lo⟩
    exact Int.le_trans this hx_lo
  have hprod_hi : zx * zy ≤ pmax := by
    have : max (lx * zy) (ux * zy) ≤ pmax := by
      apply Int.max_le.mpr
      exact ⟨Int.le_trans hl_hi (Int.max_le.mpr ⟨d1, d2⟩),
             Int.le_trans hu_hi (Int.max_le.mpr ⟨d3, d4⟩)⟩
    exact Int.le_trans hx_hi this
  refine ⟨?_, by omega, by omega⟩
  unfold SignedFits at *
  rw [BitVec.toInt_mul, hx, hy]
  exact bmod_64_of_bounds (by omega) (by omega)

/-! ### Guarded integral multiplicative cancellation -/

theorem cancelPosLe {c a b : Int} (hc : 0 ≤ c - 1) (hp : 0 ≤ c * b - c * a) :
    0 ≤ b - a := by
  by_cases h : b < a
  · have h1 : a - b ≥ 1 := by omega
    have hm : c * 1 ≤ c * (a - b) := Int.mul_le_mul_of_nonneg_left h1 (by omega)
    rw [Int.mul_sub, Int.mul_one] at hm
    omega
  · omega

theorem cancelPosLt {c a b : Int} (hc : 0 ≤ c - 1) (hp : 0 ≤ c * b - c * a - 1) :
    0 ≤ b - a - 1 := by
  by_cases h : b ≤ a
  · have hm : c * b ≤ c * a := Int.mul_le_mul_of_nonneg_left h (by omega)
    omega
  · omega

theorem cancelNegLe {c a b : Int} (hc : 0 ≤ -c - 1) (hp : 0 ≤ c * b - c * a) :
    0 ≤ a - b := by
  have hc' : 0 ≤ (-c) - 1 := by omega
  have hp' : 0 ≤ (-c) * a - (-c) * b := by
    rw [Int.neg_mul, Int.neg_mul]
    omega
  exact cancelPosLe hc' hp'

theorem cancelNegLt {c a b : Int} (hc : 0 ≤ -c - 1) (hp : 0 ≤ c * b - c * a - 1) :
    0 ≤ a - b - 1 := by
  have hc' : 0 ≤ (-c) - 1 := by omega
  have hp' : 0 ≤ (-c) * a - (-c) * b - 1 := by
    rw [Int.neg_mul, Int.neg_mul]
    omega
  exact cancelPosLt hc' hp'

theorem cancelNzEq {wc : W} {c a b : Int}
    (hc_fits : SignedFits wc c) (hnz : wc ≠ 0)
    (hle : 0 ≤ c * b - c * a) (hge : 0 ≤ c * a - c * b) :
    0 ≤ b - a ∧ 0 ≤ a - b := by
  have hcz : c ≠ 0 := by
    intro h0
    apply hnz
    apply BitVec.eq_of_toInt_eq
    rw [hc_fits, h0]
    decide
  by_cases hpos : 0 < c
  · exact ⟨cancelPosLe (by omega) hle, cancelPosLe (by omega) hge⟩
  · have hneg : c < 0 := by omega
    exact ⟨cancelNegLe (by omega) hge, cancelNegLe (by omega) hle⟩

/-! ### Assumption and conclusion bridges between `BitVec 64` and `LinIneq` -/

theorem assumeLe {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : wx.toInt ≤ wy.toInt) :
    0 ≤ zy - zx := by unfold SignedFits at *; omega

theorem assumeLt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : wx.toInt < wy.toInt) :
    0 ≤ zy - zx - 1 := by unfold SignedFits at *; omega

theorem assumeGe {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : wx.toInt ≥ wy.toInt) :
    0 ≤ zx - zy := by unfold SignedFits at *; omega

theorem assumeGt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : wx.toInt > wy.toInt) :
    0 ≤ zx - zy - 1 := by unfold SignedFits at *; omega

theorem assumeNotLe {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : ¬ (wx.toInt ≤ wy.toInt)) :
    0 ≤ zx - zy - 1 := by unfold SignedFits at *; omega

theorem assumeNotLt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : ¬ (wx.toInt < wy.toInt)) :
    0 ≤ zx - zy := by unfold SignedFits at *; omega

theorem assumeNotGe {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : ¬ (wx.toInt ≥ wy.toInt)) :
    0 ≤ zy - zx - 1 := by unfold SignedFits at *; omega

theorem assumeNotGt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : ¬ (wx.toInt > wy.toInt)) :
    0 ≤ zy - zx := by unfold SignedFits at *; omega

theorem assumeEqLo {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : wx = wy) :
    0 ≤ zy - zx := by unfold SignedFits at *; subst h; omega

theorem assumeEqHi {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : wx = wy) :
    0 ≤ zx - zy := by unfold SignedFits at *; subst h; omega

theorem assumeNotNeLo {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : ¬ (wx ≠ wy)) :
    0 ≤ zy - zx := by
  have heq : wx = wy := Classical.not_not.mp h
  exact assumeEqLo hx hy heq

theorem assumeNotNeHi {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : ¬ (wx ≠ wy)) :
    0 ≤ zx - zy := by
  have heq : wx = wy := Classical.not_not.mp h
  exact assumeEqHi hx hy heq

theorem finishLe {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : 0 ≤ zy - zx) :
    wx.toInt ≤ wy.toInt := by unfold SignedFits at *; omega

theorem finishLt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : 0 ≤ zy - zx - 1) :
    wx.toInt < wy.toInt := by unfold SignedFits at *; omega

theorem finishGe {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : 0 ≤ zx - zy) :
    wx.toInt ≥ wy.toInt := by unfold SignedFits at *; omega

theorem finishGt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : 0 ≤ zx - zy - 1) :
    wx.toInt > wy.toInt := by unfold SignedFits at *; omega

theorem finishEq {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy)
    (hle : 0 ≤ zy - zx) (hge : 0 ≤ zx - zy) :
    wx = wy := by
  apply BitVec.eq_of_toInt_eq
  unfold SignedFits at *
  omega

theorem finishNeLt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : 0 ≤ zy - zx - 1) :
    wx ≠ wy := by
  intro heq
  subst heq
  unfold SignedFits at *
  omega

theorem finishNeGt {wx wy : W} {zx zy : Int}
    (hx : SignedFits wx zx) (hy : SignedFits wy zy) (h : 0 ≤ zx - zy - 1) :
    wx ≠ wy := by
  intro heq
  subst heq
  unfold SignedFits at *
  omega

theorem contradiction (P : Prop) {zenv : List Int} {c : Int}
    (h : LinIneq.Holds zenv { coeffs := [], const := c })
    (hneg : decide (c < 0) = true) : P := by
  unfold LinIneq.Holds LinIneq.eval LinIneq.evalTerms at h
  dsimp only at h
  have hc : c < 0 := of_decide_eq_true hneg
  omega

def LinIneq.negate (l : LinIneq) : LinIneq :=
  { coeffs := LinIneq.scaleTerms (-1) l.coeffs, const := -l.const - 1 }

theorem LinIneq.negate_holds_of_not (zenv : List Int) (l : LinIneq)
    (hnot : ¬ l.Holds zenv) : l.negate.Holds zenv := by
  unfold LinIneq.Holds LinIneq.eval LinIneq.negate at *
  simp only [LinIneq.scaleTerms_eval]
  omega

theorem checkLinRefute_sound (zenv : List Int) (hyps : List LinIneq)
    (steps : List LinStep) (idx : Nat) (c : Int) (target : LinIneq)
    (hhyps : LinHypsHold zenv hyps)
    (hcheck : (checkLinAt (target.negate :: hyps) steps idx { coeffs := [], const := c } &&
               decide (c < 0)) = true) :
    target.Holds zenv := by
  simp only [Bool.and_eq_true] at hcheck
  exact Classical.byContradiction fun hnot =>
    have hfull : LinHypsHold zenv (target.negate :: hyps) :=
      ⟨LinIneq.negate_holds_of_not zenv target hnot, hhyps⟩
    have hcontra := checkLinAt_sound zenv (target.negate :: hyps) steps idx
      { coeffs := [], const := c } hfull hcheck.1
    contradiction False hcontra hcheck.2

def LinIneq.ofList : List (Nat × Int) → Int → LinIneq
  | [], k => { coeffs := [], const := k }
  | (i, c) :: rest, k =>
    let tail := ofList rest k
    { coeffs := addTerms (scaleTerms c [(i, 1)]) tail.coeffs, const := k }

theorem LinIneq.ofList_const : ∀ (ts : List (Nat × Int)) (k : Int), (ofList ts k).const = k
  | [], _ => rfl
  | _ :: _, _ => rfl

theorem LinIneq.ofList_evalTerms (zenv : List Int) :
    ∀ (ts : List (Nat × Int)) (k : Int),
      evalTerms zenv (ofList ts k).coeffs = evalTerms zenv ts
  | [], _ => rfl
  | (i, c) :: rest, k => by
    simp only [ofList, addTerms_eval, scaleTerms_eval, ofList_evalTerms zenv rest k,
               evalTerms, Int.one_mul, Int.add_zero]

theorem LinIneq.ofList_eval (zenv : List Int) (ts : List (Nat × Int)) (k : Int) :
    (ofList ts k).eval zenv = evalTerms zenv ts + k := by
  unfold eval
  rw [ofList_evalTerms, ofList_const]

/-! ### Indexed `LinIneq` combinators for tactic-free proof emission -/

theorem inputLowerLin (zenv : List Int) (i : Nat) (w : W) (h : zenv.getD i 0 = w.toInt) :
    (LinIneq.ofList [(i, 1)] 9223372036854775808).Holds zenv := by
  unfold LinIneq.Holds
  rw [LinIneq.ofList_eval]
  simp only [LinIneq.evalTerms, h]
  have := BitVec.le_toInt (x := w)
  omega

theorem inputUpperLin (zenv : List Int) (i : Nat) (w : W) (h : zenv.getD i 0 = w.toInt) :
    (LinIneq.ofList [(i, -1)] 9223372036854775807).Holds zenv := by
  unfold LinIneq.Holds
  rw [LinIneq.ofList_eval]
  simp only [LinIneq.evalTerms, h]
  have := BitVec.toInt_lt (x := w)
  omega

theorem exactLoLin (zenv : List Int) (i : Nat) (v : Int) (h : zenv.getD i 0 = v) :
    (LinIneq.ofList [(i, 1)] (-v)).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem exactHiLin (zenv : List Int) (i : Nat) (v : Int) (h : zenv.getD i 0 = v) :
    (LinIneq.ofList [(i, -1)] v).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem rangeLowerLin (zenv : List Int) (i : Nat) (lo : Int) (h : lo ≤ zenv.getD i 0) :
    (LinIneq.ofList [(i, 1)] (-lo)).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem rangeUpperLin (zenv : List Int) (i : Nat) (hi_inclusive : Int)
    (h : zenv.getD i 0 ≤ hi_inclusive) :
    (LinIneq.ofList [(i, -1)] hi_inclusive).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem defAddLoLin (zenv : List Int) (n l r : Nat)
    (h : zenv.getD n 0 = zenv.getD l 0 + zenv.getD r 0) :
    (LinIneq.ofList [(n, 1), (l, -1), (r, -1)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem defAddHiLin (zenv : List Int) (n l r : Nat)
    (h : zenv.getD n 0 = zenv.getD l 0 + zenv.getD r 0) :
    (LinIneq.ofList [(n, -1), (l, 1), (r, 1)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem defSubLoLin (zenv : List Int) (n l r : Nat)
    (h : zenv.getD n 0 = zenv.getD l 0 - zenv.getD r 0) :
    (LinIneq.ofList [(n, 1), (l, -1), (r, 1)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem defSubHiLin (zenv : List Int) (n l r : Nat)
    (h : zenv.getD n 0 = zenv.getD l 0 - zenv.getD r 0) :
    (LinIneq.ofList [(n, -1), (l, 1), (r, -1)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem defNegLoLin (zenv : List Int) (n a : Nat)
    (h : zenv.getD n 0 = - zenv.getD a 0) :
    (LinIneq.ofList [(n, 1), (a, 1)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem defNegHiLin (zenv : List Int) (n a : Nat)
    (h : zenv.getD n 0 = - zenv.getD a 0) :
    (LinIneq.ofList [(n, -1), (a, -1)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem defScaleLoLin (zenv : List Int) (n a : Nat) (k : Int)
    (h : zenv.getD n 0 = k * zenv.getD a 0) :
    (LinIneq.ofList [(n, 1), (a, -k)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]
  have : (-k) * zenv.getD a 0 = -(k * zenv.getD a 0) := Int.neg_mul k _
  omega

theorem defScaleHiLin (zenv : List Int) (n a : Nat) (k : Int)
    (h : zenv.getD n 0 = k * zenv.getD a 0) :
    (LinIneq.ofList [(n, -1), (a, k)] 0).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms, h]; omega

theorem boundLowerLin (zenv : List Int) (n : Nat) (lo : Int)
    (h : 0 ≤ zenv.getD n 0 - lo) :
    (LinIneq.ofList [(n, 1)] (-lo)).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem boundUpperLin (zenv : List Int) (n : Nat) (hi : Int)
    (h : 0 ≤ hi - zenv.getD n 0) :
    (LinIneq.ofList [(n, -1)] hi).Holds zenv := by
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem addFitsLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (hlo : (LinIneq.ofList [(l, 1), (r, 1)] 9223372036854775808).Holds zenv)
    (hhi : (LinIneq.ofList [(l, -1), (r, -1)] 9223372036854775807).Holds zenv) :
    SignedFits (wx + wy) (zenv.getD l 0 + zenv.getD r 0) := by
  unfold LinIneq.Holds at hlo hhi
  rw [LinIneq.ofList_eval] at hlo hhi
  simp only [LinIneq.evalTerms] at hlo hhi
  exact SignedFits.add hx hy (by omega) (by omega)

theorem subFitsLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (hlo : (LinIneq.ofList [(l, 1), (r, -1)] 9223372036854775808).Holds zenv)
    (hhi : (LinIneq.ofList [(l, -1), (r, 1)] 9223372036854775807).Holds zenv) :
    SignedFits (wx - wy) (zenv.getD l 0 - zenv.getD r 0) := by
  unfold LinIneq.Holds at hlo hhi
  rw [LinIneq.ofList_eval] at hlo hhi
  simp only [LinIneq.evalTerms] at hlo hhi
  exact SignedFits.sub hx hy (by omega) (by omega)

theorem negFitsLin (zenv : List Int) (a : Nat) {wx : W}
    (hx : SignedFits wx (zenv.getD a 0))
    (hhi : (LinIneq.ofList [(a, 1)] 9223372036854775807).Holds zenv) :
    SignedFits (-wx) (- zenv.getD a 0) := by
  unfold LinIneq.Holds at hhi
  rw [LinIneq.ofList_eval] at hhi
  simp only [LinIneq.evalTerms] at hhi
  exact SignedFits.neg hx (by omega)

theorem scaleLeftFitsLin (zenv : List Int) (a : Nat) {kw wx : W} (kz : Int)
    (hk : (kw.toInt == kz) = true)
    (hx : SignedFits wx (zenv.getD a 0))
    (hlo : (LinIneq.ofList [(a, kz)] 9223372036854775808).Holds zenv)
    (hhi : (LinIneq.ofList [(a, -kz)] 9223372036854775807).Holds zenv) :
    SignedFits (kw * wx) (kz * zenv.getD a 0) := by
  unfold LinIneq.Holds at hlo hhi
  rw [LinIneq.ofList_eval] at hlo hhi
  simp only [LinIneq.evalTerms] at hlo hhi
  have : (-kz) * zenv.getD a 0 = -(kz * zenv.getD a 0) := Int.neg_mul kz _
  exact SignedFits.scaleLeft hk hx (by omega) (by omega)

theorem scaleRightFitsLin (zenv : List Int) (a : Nat) {wx kw : W} (kz : Int)
    (hx : SignedFits wx (zenv.getD a 0))
    (hk : (kw.toInt == kz) = true)
    (hlo : (LinIneq.ofList [(a, kz)] 9223372036854775808).Holds zenv)
    (hhi : (LinIneq.ofList [(a, -kz)] 9223372036854775807).Holds zenv) :
    SignedFits (wx * kw) (kz * zenv.getD a 0) := by
  rw [BitVec.mul_comm]
  exact scaleLeftFitsLin zenv a kz hk hx hlo hhi

theorem squareFitsLin (zenv : List Int) (a : Nat) {wx wy : W} (m : Int)
    (hx : SignedFits wx (zenv.getD a 0)) (hy : SignedFits wy (zenv.getD a 0))
    (hm : (0 ≤ m && m ≤ 3037000499) = true)
    (hlo : (LinIneq.ofList [(a, 1)] m).Holds zenv)
    (hhi : (LinIneq.ofList [(a, -1)] m).Holds zenv) :
    SignedFits (wx * wy) (zenv.getD a 0 * zenv.getD a 0) ∧
    0 ≤ zenv.getD a 0 * zenv.getD a 0 - 0 ∧
    0 ≤ m * m - zenv.getD a 0 * zenv.getD a 0 := by
  unfold LinIneq.Holds at hlo hhi
  rw [LinIneq.ofList_eval] at hlo hhi
  simp only [LinIneq.evalTerms] at hlo hhi
  have ⟨hf, h1, h2⟩ := SignedFits.square hx hy hm (by omega) (by omega)
  exact ⟨hf, by omega, h2⟩

theorem mulBoundedFitsLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (lx ux ly uy pmin pmax : Int)
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (hlx : (LinIneq.ofList [(l, 1)] (-lx)).Holds zenv)
    (hux : (LinIneq.ofList [(l, -1)] ux).Holds zenv)
    (hly : (LinIneq.ofList [(r, 1)] (-ly)).Holds zenv)
    (huy : (LinIneq.ofList [(r, -1)] uy).Holds zenv)
    (hc : checkMulCorners lx ux ly uy pmin pmax = true) :
    SignedFits (wx * wy) (zenv.getD l 0 * zenv.getD r 0) ∧
    0 ≤ zenv.getD l 0 * zenv.getD r 0 - pmin ∧
    0 ≤ pmax - zenv.getD l 0 * zenv.getD r 0 := by
  unfold LinIneq.Holds at hlx hux hly huy
  rw [LinIneq.ofList_eval] at hlx hux hly huy
  simp only [LinIneq.evalTerms] at hlx hux hly huy
  exact SignedFits.mulBounded hx hy (by omega) (by omega) (by omega) (by omega) hc

theorem assumeLeLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : wx.toInt ≤ wy.toInt) :
    (LinIneq.ofList [(r, 1), (l, -1)] 0).Holds zenv := by
  have := assumeLe hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeLtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : wx.toInt < wy.toInt) :
    (LinIneq.ofList [(r, 1), (l, -1)] (-1)).Holds zenv := by
  have := assumeLt hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeGeLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : wx.toInt ≥ wy.toInt) :
    (LinIneq.ofList [(l, 1), (r, -1)] 0).Holds zenv := by
  have := assumeGe hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeGtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : wx.toInt > wy.toInt) :
    (LinIneq.ofList [(l, 1), (r, -1)] (-1)).Holds zenv := by
  have := assumeGt hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeNotLeLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : ¬ (wx.toInt ≤ wy.toInt)) :
    (LinIneq.ofList [(l, 1), (r, -1)] (-1)).Holds zenv := by
  have := assumeNotLe hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeNotLtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : ¬ (wx.toInt < wy.toInt)) :
    (LinIneq.ofList [(l, 1), (r, -1)] 0).Holds zenv := by
  have := assumeNotLt hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeNotGeLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : ¬ (wx.toInt ≥ wy.toInt)) :
    (LinIneq.ofList [(r, 1), (l, -1)] (-1)).Holds zenv := by
  have := assumeNotGe hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeNotGtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : ¬ (wx.toInt > wy.toInt)) :
    (LinIneq.ofList [(r, 1), (l, -1)] 0).Holds zenv := by
  have := assumeNotGt hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeEqLoLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : wx = wy) :
    (LinIneq.ofList [(r, 1), (l, -1)] 0).Holds zenv := by
  have := assumeEqLo hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeEqHiLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : wx = wy) :
    (LinIneq.ofList [(l, 1), (r, -1)] 0).Holds zenv := by
  have := assumeEqHi hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeNotNeLoLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : ¬ (wx ≠ wy)) :
    (LinIneq.ofList [(r, 1), (l, -1)] 0).Holds zenv := by
  have := assumeNotNeLo hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem assumeNotNeHiLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : ¬ (wx ≠ wy)) :
    (LinIneq.ofList [(l, 1), (r, -1)] 0).Holds zenv := by
  have := assumeNotNeHi hx hy h
  unfold LinIneq.Holds; rw [LinIneq.ofList_eval]; simp only [LinIneq.evalTerms]; omega

theorem cancelPosLeLin (zenv : List Int) (fc a b mla mrb : Nat)
    (hmla : zenv.getD mla 0 = zenv.getD fc 0 * zenv.getD a 0)
    (hmrb : zenv.getD mrb 0 = zenv.getD fc 0 * zenv.getD b 0)
    (hc : (LinIneq.ofList [(fc, 1)] (-1)).Holds zenv)
    (hp : (LinIneq.ofList [(mrb, 1), (mla, -1)] 0).Holds zenv) :
    (LinIneq.ofList [(b, 1), (a, -1)] 0).Holds zenv := by
  unfold LinIneq.Holds at *
  rw [LinIneq.ofList_eval] at *
  simp only [LinIneq.evalTerms, hmla, hmrb] at *
  have := cancelPosLe (c := zenv.getD fc 0) (a := zenv.getD a 0) (b := zenv.getD b 0)
    (by omega) (by omega)
  omega

theorem cancelPosLtLin (zenv : List Int) (fc a b mla mrb : Nat)
    (hmla : zenv.getD mla 0 = zenv.getD fc 0 * zenv.getD a 0)
    (hmrb : zenv.getD mrb 0 = zenv.getD fc 0 * zenv.getD b 0)
    (hc : (LinIneq.ofList [(fc, 1)] (-1)).Holds zenv)
    (hp : (LinIneq.ofList [(mrb, 1), (mla, -1)] (-1)).Holds zenv) :
    (LinIneq.ofList [(b, 1), (a, -1)] (-1)).Holds zenv := by
  unfold LinIneq.Holds at *
  rw [LinIneq.ofList_eval] at *
  simp only [LinIneq.evalTerms, hmla, hmrb] at *
  have := cancelPosLt (c := zenv.getD fc 0) (a := zenv.getD a 0) (b := zenv.getD b 0)
    (by omega) (by omega)
  omega

theorem cancelNegLeLin (zenv : List Int) (fc a b mla mrb : Nat)
    (hmla : zenv.getD mla 0 = zenv.getD fc 0 * zenv.getD a 0)
    (hmrb : zenv.getD mrb 0 = zenv.getD fc 0 * zenv.getD b 0)
    (hc : (LinIneq.ofList [(fc, -1)] (-1)).Holds zenv)
    (hp : (LinIneq.ofList [(mrb, 1), (mla, -1)] 0).Holds zenv) :
    (LinIneq.ofList [(a, 1), (b, -1)] 0).Holds zenv := by
  unfold LinIneq.Holds at *
  rw [LinIneq.ofList_eval] at *
  simp only [LinIneq.evalTerms, hmla, hmrb] at *
  have := cancelNegLe (c := zenv.getD fc 0) (a := zenv.getD a 0) (b := zenv.getD b 0)
    (by omega) (by omega)
  omega

theorem cancelNegLtLin (zenv : List Int) (fc a b mla mrb : Nat)
    (hmla : zenv.getD mla 0 = zenv.getD fc 0 * zenv.getD a 0)
    (hmrb : zenv.getD mrb 0 = zenv.getD fc 0 * zenv.getD b 0)
    (hc : (LinIneq.ofList [(fc, -1)] (-1)).Holds zenv)
    (hp : (LinIneq.ofList [(mrb, 1), (mla, -1)] (-1)).Holds zenv) :
    (LinIneq.ofList [(a, 1), (b, -1)] (-1)).Holds zenv := by
  unfold LinIneq.Holds at *
  rw [LinIneq.ofList_eval] at *
  simp only [LinIneq.evalTerms, hmla, hmrb] at *
  have := cancelNegLt (c := zenv.getD fc 0) (a := zenv.getD a 0) (b := zenv.getD b 0)
    (by omega) (by omega)
  omega

theorem cancelNzEqLoLin (zenv : List Int) (fc a b mla mrb : Nat) {wc : W}
    (hc_fits : SignedFits wc (zenv.getD fc 0))
    (hnz : wc ≠ 0)
    (hmla : zenv.getD mla 0 = zenv.getD fc 0 * zenv.getD a 0)
    (hmrb : zenv.getD mrb 0 = zenv.getD fc 0 * zenv.getD b 0)
    (hle : (LinIneq.ofList [(mrb, 1), (mla, -1)] 0).Holds zenv)
    (hge : (LinIneq.ofList [(mla, 1), (mrb, -1)] 0).Holds zenv) :
    (LinIneq.ofList [(b, 1), (a, -1)] 0).Holds zenv := by
  unfold LinIneq.Holds at *
  rw [LinIneq.ofList_eval] at *
  simp only [LinIneq.evalTerms, hmla, hmrb] at *
  have ⟨h1, _⟩ := cancelNzEq hc_fits hnz
    (a := zenv.getD a 0) (b := zenv.getD b 0) (by omega) (by omega)
  omega

theorem cancelNzEqHiLin (zenv : List Int) (fc a b mla mrb : Nat) {wc : W}
    (hc_fits : SignedFits wc (zenv.getD fc 0))
    (hnz : wc ≠ 0)
    (hmla : zenv.getD mla 0 = zenv.getD fc 0 * zenv.getD a 0)
    (hmrb : zenv.getD mrb 0 = zenv.getD fc 0 * zenv.getD b 0)
    (hle : (LinIneq.ofList [(mrb, 1), (mla, -1)] 0).Holds zenv)
    (hge : (LinIneq.ofList [(mla, 1), (mrb, -1)] 0).Holds zenv) :
    (LinIneq.ofList [(a, 1), (b, -1)] 0).Holds zenv := by
  unfold LinIneq.Holds at *
  rw [LinIneq.ofList_eval] at *
  simp only [LinIneq.evalTerms, hmla, hmrb] at *
  have ⟨_, h2⟩ := cancelNzEq hc_fits hnz
    (a := zenv.getD a 0) (b := zenv.getD b 0) (by omega) (by omega)
  omega

theorem finishLeLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : (LinIneq.ofList [(r, 1), (l, -1)] 0).Holds zenv) :
    wx.toInt ≤ wy.toInt := by
  unfold LinIneq.Holds at h; rw [LinIneq.ofList_eval] at h; simp only [LinIneq.evalTerms] at h
  exact finishLe hx hy (by omega)

theorem finishLtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : (LinIneq.ofList [(r, 1), (l, -1)] (-1)).Holds zenv) :
    wx.toInt < wy.toInt := by
  unfold LinIneq.Holds at h; rw [LinIneq.ofList_eval] at h; simp only [LinIneq.evalTerms] at h
  exact finishLt hx hy (by omega)

theorem finishGeLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : (LinIneq.ofList [(l, 1), (r, -1)] 0).Holds zenv) :
    wx.toInt ≥ wy.toInt := by
  unfold LinIneq.Holds at h; rw [LinIneq.ofList_eval] at h; simp only [LinIneq.evalTerms] at h
  exact finishGe hx hy (by omega)

theorem finishGtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : (LinIneq.ofList [(l, 1), (r, -1)] (-1)).Holds zenv) :
    wx.toInt > wy.toInt := by
  unfold LinIneq.Holds at h; rw [LinIneq.ofList_eval] at h; simp only [LinIneq.evalTerms] at h
  exact finishGt hx hy (by omega)

theorem finishEqLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (hle : (LinIneq.ofList [(r, 1), (l, -1)] 0).Holds zenv)
    (hge : (LinIneq.ofList [(l, 1), (r, -1)] 0).Holds zenv) :
    wx = wy := by
  unfold LinIneq.Holds at hle hge; rw [LinIneq.ofList_eval] at hle hge
  simp only [LinIneq.evalTerms] at hle hge
  exact finishEq hx hy (by omega) (by omega)

theorem finishNeLtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : (LinIneq.ofList [(r, 1), (l, -1)] (-1)).Holds zenv) :
    wx ≠ wy := by
  unfold LinIneq.Holds at h; rw [LinIneq.ofList_eval] at h; simp only [LinIneq.evalTerms] at h
  exact finishNeLt hx hy (by omega)

theorem finishNeGtLin (zenv : List Int) (l r : Nat) {wx wy : W}
    (hx : SignedFits wx (zenv.getD l 0)) (hy : SignedFits wy (zenv.getD r 0))
    (h : (LinIneq.ofList [(l, 1), (r, -1)] (-1)).Holds zenv) :
    wx ≠ wy := by
  unfold LinIneq.Holds at h; rw [LinIneq.ofList_eval] at h; simp only [LinIneq.evalTerms] at h
  exact finishNeGt hx hy (by omega)

theorem add_zero_64 (w : W) : w + (0 : W) = w := BitVec.add_zero w

end HaleIR.Algebra
