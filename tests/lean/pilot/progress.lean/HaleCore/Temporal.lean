import HaleCore.Sys

namespace HaleCore

/-! # Linear certificates over the transition system (F.69, LN4)

A temporal claim's certificate is made of *linear implications*: that
hypotheses `h₁ … hₘ` (atoms `hᵢ ≥ 0`) imply a target `t ≥ 0` at every
state. The certificate is a multiplier per hypothesis and one, `κ`, for
the target, such that `κ·t − Σ λᵢ·hᵢ` has every coefficient non-negative
and a constant greater than `−κ` (Farkas). Counters are naturals, so a
non-negative coefficient contributes a non-negative amount; with `κ > 0`
the target exceeds `−1` and, an integer, is non-negative; with `κ = 0` the
hypotheses cannot hold together.

The check computes over dense coefficient lists, one entry per counter
(the system's `vars`), so a counter named twice in a sparse `Lin` is
summed once. -/

/-- Add `c` at position `v` of a dense coefficient list. -/
def addAt : List Int → Nat → Int → List Int
  | [], _, _ => []
  | x :: xs, 0, c => (x + c) :: xs
  | x :: xs, n + 1, c => x :: addAt xs n c

/-- A linear expression's coefficients, densely, over `n` counters. -/
def Lin.dense (l : Lin) (n : Nat) : List Int :=
  l.terms.foldr (fun t d => addAt d t.1 t.2) (List.replicate n 0)

/-- `Σ d[i]·s(k+i)`. -/
def dsum : List Int → State → Nat → Int
  | [], _, _ => 0
  | c :: cs, s, k => c * (s k : Int) + dsum cs s (k + 1)

theorem length_addAt (d : List Int) (v : Nat) (c : Int) : (addAt d v c).length = d.length := by
  induction d generalizing v with
  | nil => rfl
  | cons x xs ih => cases v <;> simp [addAt, ih]

theorem dsum_addAt (d : List Int) (v : Nat) (c : Int) (s : State) (k : Nat) (h : v < d.length) :
    dsum (addAt d v c) s k = c * (s (k + v) : Int) + dsum d s k := by
  induction d generalizing v k with
  | nil => simp at h
  | cons x xs ih =>
    cases v with
    | zero => simp [addAt, dsum, Int.add_mul]; omega
    | succ v =>
      simp only [addAt, dsum]
      have h' : v < xs.length := by simp at h; omega
      rw [ih v (k + 1) h']
      have : k + 1 + v = k + (v + 1) := by omega
      rw [this]; omega

theorem dsum_replicate_zero (n : Nat) (s : State) (k : Nat) : dsum (List.replicate n 0) s k = 0 := by
  induction n generalizing k with
  | zero => rfl
  | succ n ih => simp [List.replicate, dsum, ih]

theorem length_dense_aux (ts : List (Nat × Int)) (n : Nat) :
    (ts.foldr (fun t d => addAt d t.1 t.2) (List.replicate n 0)).length = n := by
  induction ts with
  | nil => simp
  | cons t ts ih => simp [length_addAt, ih]

theorem length_dense (l : Lin) (n : Nat) : (l.dense n).length = n := length_dense_aux l.terms n

/-- Every counter a linear expression names is one of the first `n`. -/
def Lin.within (l : Lin) (n : Nat) : Bool := l.terms.all (fun t => decide (t.1 < n))

theorem eval_dense_aux (ts : List (Nat × Int)) (k : Int) (n : Nat) (s : State) (h : ∀ t ∈ ts, t.1 < n) :
    ts.foldr (fun t acc => t.2 * (s t.1 : Int) + acc) k
      = dsum (ts.foldr (fun t d => addAt d t.1 t.2) (List.replicate n 0)) s 0 + k := by
  induction ts with
  | nil => simp [dsum_replicate_zero]
  | cons t ts ih =>
    simp only [List.foldr_cons]
    have hlen : t.1 < (ts.foldr (fun t d => addAt d t.1 t.2) (List.replicate n 0)).length := by
      rw [length_dense_aux]; exact h t (by simp)
    rw [dsum_addAt _ _ _ _ _ hlen, ih (fun u hu => h u (by simp [hu]))]
    simp only [Nat.zero_add]; omega

theorem Lin.eval_dense (l : Lin) (n : Nat) (s : State) (h : l.within n = true) :
    l.eval s = dsum (l.dense n) s 0 + l.const := by
  unfold Lin.within at h
  simp only [List.all_eq_true, decide_eq_true_eq] at h
  exact eval_dense_aux l.terms l.const n s h

/-- Pointwise sum of two dense lists. -/
def vadd : List Int → List Int → List Int
  | a :: as, b :: bs => (a + b) :: vadd as bs
  | _, _ => []

/-- A dense list scaled. -/
def vscale (c : Int) (d : List Int) : List Int := d.map (c * ·)

theorem dsum_vadd (a b : List Int) (s : State) (k : Nat) (h : a.length = b.length) :
    dsum (vadd a b) s k = dsum a s k + dsum b s k := by
  induction a generalizing b k with
  | nil => cases b <;> simp_all [vadd, dsum]
  | cons x xs ih =>
    cases b with
    | nil => simp at h
    | cons y ys =>
      simp only [vadd, dsum]
      rw [ih ys (k + 1) (by simpa using h)]
      rw [Int.add_mul]; omega

theorem length_vadd (a b : List Int) (h : a.length = b.length) : (vadd a b).length = a.length := by
  induction a generalizing b with
  | nil => cases b <;> simp [vadd]
  | cons x xs ih => cases b with
    | nil => simp at h
    | cons y ys => simp [vadd, ih ys (by simpa using h)]

theorem dsum_vscale (c : Int) (a : List Int) (s : State) (k : Nat) :
    dsum (vscale c a) s k = c * dsum a s k := by
  induction a generalizing k with
  | nil => simp [vscale, dsum]
  | cons x xs ih =>
    simp only [vscale, List.map_cons, dsum] at *
    rw [ih]; rw [Int.mul_add, Int.mul_assoc]

theorem dsum_nonneg (d : List Int) (s : State) (k : Nat) (h : ∀ x ∈ d, 0 ≤ x) : 0 ≤ dsum d s k := by
  induction d generalizing k with
  | nil => simp [dsum]
  | cons x xs ih =>
    simp only [dsum]
    have hx : 0 ≤ x := h x (by simp)
    have := ih (k + 1) (fun y hy => h y (by simp [hy]))
    have : 0 ≤ x * (s k : Int) := Int.mul_nonneg hx (Int.natCast_nonneg _)
    omega

/-- A linear implication's certificate: `κ` for the target and a
multiplier per hypothesis, in order. -/
structure FCert where
  kappa : Nat
  lambdas : List Nat
deriving DecidableEq, Repr

/-- `Σ λᵢ·hᵢ`, densely, and its constant. -/
def wsum (n : Nat) : List (Nat × Lin) → List Int × Int
  | [] => (List.replicate n 0, 0)
  | (c, h) :: r => let w := wsum n r; (vadd (vscale (c : Int) (h.dense n)) w.1, (c : Int) * h.const + w.2)

theorem length_wsum (n : Nat) (ps : List (Nat × Lin)) : (wsum n ps).1.length = n := by
  induction ps with
  | nil => simp [wsum]
  | cons p ps ih =>
    simp only [wsum]
    rw [length_vadd]
    · simp [vscale, length_dense]
    · simp [vscale, length_dense, ih]

/-- `Σ λᵢ·hᵢ(s)`. -/
def weighted (ps : List (Nat × Lin)) (s : State) : Int :=
  ps.foldr (fun p acc => (p.1 : Int) * p.2.eval s + acc) 0

theorem wsum_eval (n : Nat) (ps : List (Nat × Lin)) (s : State) (h : ∀ p ∈ ps, p.2.within n = true) :
    dsum (wsum n ps).1 s 0 + (wsum n ps).2 = weighted ps s := by
  induction ps with
  | nil => simp [wsum, weighted, dsum_replicate_zero]
  | cons p ps ih =>
    obtain ⟨c, l⟩ := p
    simp only [wsum, weighted, List.foldr_cons]
    have hl : l.within n = true := h (c, l) (by simp)
    have hr := ih (fun q hq => h q (by simp [hq]))
    simp only [weighted] at hr
    rw [dsum_vadd _ _ _ _ (by simp [vscale, length_dense, length_wsum]), dsum_vscale, Lin.eval_dense l n s hl]
    rw [← hr]; rw [Int.mul_add]; omega

theorem weighted_nonneg (ps : List (Nat × Lin)) (s : State) (h : ∀ p ∈ ps, p.2.holds s) : 0 ≤ weighted ps s := by
  induction ps with
  | nil => simp [weighted]
  | cons p ps ih =>
    simp only [weighted, List.foldr_cons] at *
    have hp : 0 ≤ p.2.eval s := h p (by simp)
    have := ih (fun q hq => h q (by simp [hq]))
    have : 0 ≤ (p.1 : Int) * p.2.eval s := Int.mul_nonneg (Int.natCast_nonneg _) hp
    omega

/-- The check: `κ·t − Σ λᵢ·hᵢ` has non-negative coefficients and a constant
above `−κ`; every expression names counters below `n`. -/
def FCert.ok (n : Nat) (hyps : List Lin) (t : Lin) (c : FCert) : Bool :=
  c.lambdas.length == hyps.length && t.within n && hyps.all (·.within n) &&
  (vadd (vscale (c.kappa : Int) (t.dense n)) (vscale (-1) (wsum n (c.lambdas.zip hyps)).1)).all (fun x => decide (0 ≤ x)) &&
  decide (-(c.kappa : Int) < (c.kappa : Int) * t.const - (wsum n (c.lambdas.zip hyps)).2)

theorem kappa_pos_div {k t : Int} (hk : 0 < k) (h : -k < k * t) : 0 ≤ t := by
  by_cases ht : 0 ≤ t
  · exact ht
  · have : t ≤ -1 := by omega
    have : k * t ≤ k * (-1) := Int.mul_le_mul_of_nonneg_left this (Int.le_of_lt hk)
    omega

theorem FCert.sound (n : Nat) (hyps : List Lin) (t : Lin) (c : FCert) (hc : c.ok n hyps t = true)
    (s : State) (hh : ∀ h ∈ hyps, h.holds s) : t.holds s := by
  unfold FCert.ok at hc
  simp only [Bool.and_eq_true, beq_iff_eq, List.all_eq_true, decide_eq_true_eq] at hc
  obtain ⟨⟨⟨⟨hlen, ht⟩, hw⟩, hpos⟩, hconst⟩ := hc
  have hzip : ∀ p ∈ c.lambdas.zip hyps, p.2.within n = true := by
    intro p hp; exact hw p.2 (List.of_mem_zip hp).2
  have hholds : ∀ p ∈ c.lambdas.zip hyps, p.2.holds s := by
    intro p hp; exact hh p.2 (List.of_mem_zip hp).2
  have hW := wsum_eval n (c.lambdas.zip hyps) s hzip
  have hWnn := weighted_nonneg (c.lambdas.zip hyps) s hholds
  have hlenW := length_wsum n (c.lambdas.zip hyps)
  -- the combination's coefficients are non-negative
  have hcomb := dsum_nonneg _ s 0 hpos
  rw [dsum_vadd _ _ _ _ (by simp [vscale, length_dense, hlenW]), dsum_vscale, dsum_vscale] at hcomb
  have hte := Lin.eval_dense t n s ht
  unfold Lin.holds
  by_cases hk : c.kappa = 0
  · -- the hypotheses contradict each other
    simp [hk] at hconst hcomb
    omega
  · have hkpos : 0 < (c.kappa : Int) := by omega
    apply kappa_pos_div hkpos
    rw [hte, Int.mul_add]
    omega

/-! ## A step's least move, and inductive invariants -/

/-- The least a step moves `Σ d[i]·x(k+i)` by: each coefficient times its
counter's low end when non-negative, its high end when negative; `none`
when that end is unbounded. -/
def dmin (st : Transition) : List Int → Nat → Option Int
  | [], _ => some 0
  | c :: cs, k =>
    match dmin st cs (k + 1) with
    | none => none
    | some rest =>
      if 0 ≤ c then some (c * (st.bounds k).1 + rest)
      else match (st.bounds k).2 with
        | some h => some (c * h + rest)
        | none => none

theorem dmin_le (st : Transition) (s s' : State)
    (hp : ∀ v, (st.bounds v).1 ≤ (s' v : Int) - (s v : Int) ∧ ∀ h, (st.bounds v).2 = some h → (s' v : Int) - (s v : Int) ≤ h) :
    ∀ (d : List Int) (k : Nat) (m : Int), dmin st d k = some m → dsum d s k + m ≤ dsum d s' k := by
  intro d
  induction d with
  | nil => intro k m h; simp [dmin] at h; subst h; simp [dsum]
  | cons c cs ih =>
    intro k m h
    simp only [dmin] at h
    split at h
    · simp at h
    · rename_i rest hrest
      have ihr := ih (k + 1) rest hrest
      simp only [dsum]
      obtain ⟨hlo, hhi⟩ := hp k
      by_cases hc : 0 ≤ c
      · simp [hc] at h; subst h
        have : c * (st.bounds k).1 ≤ c * ((s' k : Int) - (s k : Int)) := Int.mul_le_mul_of_nonneg_left hlo hc
        rw [Int.mul_sub] at this
        omega
      · simp [hc] at h
        split at h
        · rename_i hv heq
          simp at h; subst h
          have hle := hhi hv heq
          have : c * hv ≤ c * ((s' k : Int) - (s k : Int)) :=
            Int.mul_le_mul_of_nonpos_left (by omega) hle
          rw [Int.mul_sub] at this
          omega
        · simp at h

/-- `l` with its constant moved by the least the step moves it: what must
hold before the step for `l` to hold after it. -/
def Lin.shift (l : Lin) (st : Transition) (n : Nat) : Option Lin :=
  (dmin st (l.dense n) 0).map (fun m => { terms := l.terms, const := l.const + m })

theorem Lin.shift_sound (l : Lin) (st : Transition) (n : Nat) (t : Lin) (hw : l.within n = true)
    (hs : l.shift st n = some t) (s s' : State) (hp : st.fires s s') (ht : t.holds s) : l.holds s' := by
  unfold Lin.shift at hs
  cases hm : dmin st (l.dense n) 0 with
  | none => simp [hm] at hs
  | some m =>
    simp [hm] at hs; subst hs
    have hle := dmin_le st s s' hp.2 (l.dense n) 0 m hm
    have hw' : ({ terms := l.terms, const := l.const + m } : Lin).within n = true := hw
    have e1 := Lin.eval_dense l n s' hw
    have e2 := Lin.eval_dense { terms := l.terms, const := l.const + m } n s hw'
    have hd : ({ terms := l.terms, const := l.const + m } : Lin).dense n = l.dense n := rfl
    rw [hd] at e2
    unfold Lin.holds at *
    simp only at e2
    omega

/-- Each atom of `atoms` has a certificate that, under the invariant and
the step's guard, it holds shifted by the step. -/
def atomsOk (n : Nat) (inv : List Lin) (st : Transition) : List Lin → List FCert → Bool
  | [], [] => true
  | a :: as, c :: cs =>
    a.within n && (match a.shift st n with
      | some t => c.ok n (inv ++ st.guard) t
      | none => false) && atomsOk n inv st as cs
  | _, _ => false

/-- Every step has its atoms' certificates. -/
def stepsOk (n : Nat) (inv : List Lin) : List Transition → List (List FCert) → Bool
  | [], [] => true
  | st :: sts, cs :: css => atomsOk n inv st inv cs && stepsOk n inv sts css
  | _, _ => false

theorem atomsOk_mem (n : Nat) (inv : List Lin) (st : Transition) :
    ∀ (as : List Lin) (cs : List FCert), atomsOk n inv st as cs = true → ∀ a ∈ as,
      a.within n = true ∧ ∃ (t : Lin) (c : FCert), a.shift st n = some t ∧ c.ok n (inv ++ st.guard) t = true := by
  intro as
  induction as with
  | nil => intro cs _ a ha; simp at ha
  | cons a as ih =>
    intro cs h b hb
    cases cs with
    | nil => simp [atomsOk] at h
    | cons c cs =>
      simp only [atomsOk, Bool.and_eq_true] at h
      obtain ⟨⟨hw, hc⟩, hrest⟩ := h
      cases hb with
      | head =>
        refine ⟨hw, ?_⟩
        cases hsh : a.shift st n with
        | none => simp [hsh] at hc
        | some t => exact ⟨t, c, rfl, by simpa [hsh] using hc⟩
      | tail _ hb => exact ih cs hrest b hb

theorem stepsOk_mem (n : Nat) (inv : List Lin) :
    ∀ (sts : List Transition) (css : List (List FCert)), stepsOk n inv sts css = true →
      ∀ st ∈ sts, ∃ cs, atomsOk n inv st inv cs = true := by
  intro sts
  induction sts with
  | nil => intro css _ st h; simp at h
  | cons st sts ih =>
    intro css h st' hst
    cases css with
    | nil => simp [stepsOk] at h
    | cons cs css =>
      simp only [stepsOk, Bool.and_eq_true] at h
      cases hst with
      | head => exact ⟨cs, h.1⟩
      | tail _ hm => exact ih css h.2 st' hm

/-- An inductive invariant: its atoms, and a certificate per step and
atom. -/
structure InvCert where
  inv : List Lin
  steps : List (List FCert)
deriving DecidableEq, Repr

/-- The invariant holds at the start and every step keeps it. -/
def InvCert.ok (sys : Sys) (c : InvCert) : Bool :=
  c.inv.all (fun a => a.within sys.vars && decide (0 ≤ a.eval State.zero)) &&
  stepsOk sys.vars c.inv sys.steps c.steps

theorem InvCert.sound (sys : Sys) (c : InvCert) (hc : c.ok sys = true) :
    ∀ s, sys.Reach s → ∀ a ∈ c.inv, a.holds s := by
  unfold InvCert.ok at hc
  simp only [Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hc
  obtain ⟨hinit, hsteps⟩ := hc
  intro s hs
  induction hs with
  | start => intro a ha; exact (hinit a ha).2
  | @step s0 s1 st hmem _ hp ih =>
    intro a ha
    obtain ⟨cs, hcs⟩ := stepsOk_mem _ _ _ _ hsteps st hmem
    obtain ⟨hw, t, fc, hsh, hok⟩ := atomsOk_mem _ _ _ _ _ hcs a ha
    have hhyps : ∀ h ∈ c.inv ++ st.guard, h.holds s0 := by
      intro h hh
      rcases List.mem_append.mp hh with hi | hg
      · exact ih h hi
      · exact hp.1 h hg
    have ht := FCert.sound _ _ _ _ hok s0 hhyps
    exact Lin.shift_sound a st sys.vars t hw hsh s0 s1 hp ht

/-- Each target has a certificate from the hypotheses. -/
def implOk (n : Nat) (hyps : List Lin) : List Lin → List FCert → Bool
  | [], [] => true
  | t :: ts, c :: cs => c.ok n hyps t && implOk n hyps ts cs
  | _, _ => false

theorem implOk_sound (n : Nat) (hyps : List Lin) (s : State) (hh : ∀ h ∈ hyps, h.holds s) :
    ∀ (ts : List Lin) (cs : List FCert), implOk n hyps ts cs = true → ∀ t ∈ ts, t.holds s := by
  intro ts
  induction ts with
  | nil => intro cs _ t ht; simp at ht
  | cons t ts ih =>
    intro cs h u hu
    cases cs with
    | nil => simp [implOk] at h
    | cons c cs =>
      simp only [implOk, Bool.and_eq_true] at h
      cases hu with
      | head => exact FCert.sound _ _ _ _ h.1 _ hh
      | tail _ hu => exact ih cs h.2 u hu

/-- `−l`. -/
def Lin.neg (l : Lin) : Lin := { terms := l.terms.map (fun t => (t.1, -t.2)), const := -l.const }

theorem Lin.eval_neg (l : Lin) (s : State) : l.neg.eval s = - l.eval s := by
  unfold Lin.neg Lin.eval
  simp only
  induction l.terms with
  | nil => simp
  | cons t ts ih => simp [List.foldr_cons, ih, Int.neg_mul]; omega

/-- The atom `−1 ≥ 0`: false everywhere. -/
def Lin.absurd : Lin := { terms := [], const := -1 }

theorem Lin.absurd_false (s : State) : ¬ Lin.absurd.holds s := by
  simp [Lin.absurd, Lin.holds, Lin.eval]

/-! ## The safety claims -/

/-- `require always(P)`: every atom of `P` holds at every state the system
reaches. -/
def Sys.always (sys : Sys) (P : List Lin) : Prop := ∀ s, sys.Reach s → ∀ p ∈ P, p.holds s

/-- `require before(e₁, e₂)`: wherever `e₂` has happened, `e₁` has. -/
def Sys.before (sys : Sys) (e₁ e₂ : Lin) : Prop := ∀ s, sys.Reach s → 1 ≤ e₂.eval s → 1 ≤ e₁.eval s

/-- `forbid concurrent(e₁, e₂)`: no state the system reaches has a step of
`e₁` (by index) and a step of `e₂` both enabled. -/
def Sys.apart (sys : Sys) (as bs : List Nat) : Prop :=
  ∀ s, sys.Reach s → ∀ i ∈ as, ∀ j ∈ bs, ∀ a b, sys.steps[i]? = some a → sys.steps[j]? = some b → ¬ (a.enabled s ∧ b.enabled s)

def checkAlways (sys : Sys) (P : List Lin) (inv : InvCert) (impl : List FCert) : Bool :=
  inv.ok sys && implOk sys.vars inv.inv P impl

theorem checkAlways_sound (sys : Sys) (P : List Lin) (inv : InvCert) (impl : List FCert)
    (h : checkAlways sys P inv impl = true) : sys.always P := by
  unfold checkAlways at h
  simp only [Bool.and_eq_true] at h
  intro s hs
  exact implOk_sound _ _ s (InvCert.sound sys inv h.1 s hs) P impl h.2

def checkBefore (sys : Sys) (e₁ e₂ : Lin) (inv : InvCert) (fc : FCert) : Bool :=
  inv.ok sys && fc.ok sys.vars (inv.inv ++ [e₁.neg]) e₂.neg

theorem checkBefore_sound (sys : Sys) (e₁ e₂ : Lin) (inv : InvCert) (fc : FCert)
    (h : checkBefore sys e₁ e₂ inv fc = true) : sys.before e₁ e₂ := by
  unfold checkBefore at h
  simp only [Bool.and_eq_true] at h
  intro s hs h2
  have hinv := InvCert.sound sys inv h.1 s hs
  by_cases h1 : 1 ≤ e₁.eval s
  · exact h1
  · exfalso
    have hhyps : ∀ x ∈ inv.inv ++ [e₁.neg], x.holds s := by
      intro x hx
      rcases List.mem_append.mp hx with hi | hn
      · exact hinv x hi
      · simp at hn; subst hn; unfold Lin.holds; rw [Lin.eval_neg]; omega
    have := FCert.sound _ _ _ _ h.2 s hhyps
    unfold Lin.holds at this; rw [Lin.eval_neg] at this; omega

/-- The pairs `(i, j)` of `as × bs`, in order. -/
def pairsOf (as bs : List Nat) : List (Nat × Nat) := as.flatMap (fun i => bs.map (fun j => (i, j)))

/-- Each pair's two guards contradict the invariant. -/
def pairsOk (sys : Sys) (inv : List Lin) : List (Nat × Nat) → List FCert → Bool
  | [], [] => true
  | (i, j) :: ps, c :: cs =>
    (match sys.steps[i]?, sys.steps[j]? with
      | some a, some b => c.ok sys.vars (inv ++ a.guard ++ b.guard) Lin.absurd
      | _, _ => true) && pairsOk sys inv ps cs
  | _, _ => false

theorem pairsOk_mem (sys : Sys) (inv : List Lin) :
    ∀ (ps : List (Nat × Nat)) (cs : List FCert), pairsOk sys inv ps cs = true → ∀ p ∈ ps, ∀ a b,
      sys.steps[p.1]? = some a → sys.steps[p.2]? = some b → ∃ c : FCert, c.ok sys.vars (inv ++ a.guard ++ b.guard) Lin.absurd = true := by
  intro ps
  induction ps with
  | nil => intro cs _ p hp; simp at hp
  | cons p ps ih =>
    intro cs h q hq a b ha hb
    obtain ⟨i, j⟩ := p
    cases cs with
    | nil => simp [pairsOk] at h
    | cons c cs =>
      simp only [pairsOk, Bool.and_eq_true] at h
      cases hq with
      | head => simp only at ha hb; rw [ha, hb] at h; exact ⟨c, h.1⟩
      | tail _ hq => exact ih cs h.2 q hq a b ha hb

def checkApart (sys : Sys) (as bs : List Nat) (inv : InvCert) (cs : List FCert) : Bool :=
  inv.ok sys && pairsOk sys inv.inv (pairsOf as bs) cs

theorem checkApart_sound (sys : Sys) (as bs : List Nat) (inv : InvCert) (cs : List FCert)
    (h : checkApart sys as bs inv cs = true) : sys.apart as bs := by
  unfold checkApart at h
  simp only [Bool.and_eq_true] at h
  intro s hs i hi j hj a b ha hb ⟨hea, heb⟩
  have hp : (i, j) ∈ pairsOf as bs := by
    unfold pairsOf; simp only [List.mem_flatMap, List.mem_map]
    exact ⟨i, hi, j, hj, rfl⟩
  obtain ⟨c, hc⟩ := pairsOk_mem sys inv.inv _ cs h.2 (i, j) hp a b ha hb
  have hinv := InvCert.sound sys inv h.1 s hs
  have hhyps : ∀ x ∈ inv.inv ++ a.guard ++ b.guard, x.holds s := by
    intro x hx
    simp only [List.mem_append] at hx
    rcases hx with (hi | ha') | hb'
    · exact hinv x hi
    · exact hea x ha'
    · exact heb x hb'
  exact Lin.absurd_false s (FCert.sound _ _ _ _ hc s hhyps)

end HaleCore
