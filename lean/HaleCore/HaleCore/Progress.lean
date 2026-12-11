import HaleCore.Temporal

namespace HaleCore

/-! # Progress and conservation (F.69, LN4)

`require eventually(P) under fair(G) decreases V` and `require
conserves(C) across G` over the transition system.

**Runs.** A run is an infinite sequence of states, each step of it a step
of the system that is no teardown: a progress claim speaks of the program
before its shutdown. A run is *fair* to a list of steps (by index) when
each of them that stays enabled from some point on is taken at some point
after it — weak fairness, step by step: the runtime does not starve a
handler that has work.

**Progress.** From every reachable state at which the static tower is
born (the `born` facts: each locus's exact instances), every fair run
reaches a state where every fact of `P` holds. The certificate is a
ranking `V`, which the invariant keeps non-negative; no step of the run
raises it; and wherever some fact of `P` fails, a *helpful* step of `G`
is enabled that lowers it by at least one and that no other step can
disable. A run where `P` never holds then lowers a natural number
infinitely often and never raises it. -/

/-- The most a step moves `Σ d[i]·x(k+i)` by: each coefficient times its
counter's high end when non-negative, its low end when negative; `none`
when that end is unbounded. -/
def dmax (st : Transition) : List Int → Nat → Option Int
  | [], _ => some 0
  | c :: cs, k =>
    match dmax st cs (k + 1) with
    | none => none
    | some rest =>
      if 0 ≤ c then
        match (st.bounds k).2 with
        | some h => some (c * h + rest)
        | none => none
      else some (c * (st.bounds k).1 + rest)

theorem dmax_ge (st : Transition) (s s' : State)
    (hp : ∀ v, (st.bounds v).1 ≤ (s' v : Int) - (s v : Int) ∧ ∀ h, (st.bounds v).2 = some h → (s' v : Int) - (s v : Int) ≤ h) :
    ∀ (d : List Int) (k : Nat) (m : Int), dmax st d k = some m → dsum d s' k ≤ dsum d s k + m := by
  intro d
  induction d with
  | nil => intro k m h; simp [dmax] at h; subst h; simp [dsum]
  | cons c cs ih =>
    intro k m h
    simp only [dmax] at h
    split at h
    · simp at h
    · rename_i rest hrest
      have ihr := ih (k + 1) rest hrest
      simp only [dsum]
      obtain ⟨hlo, hhi⟩ := hp k
      by_cases hc : 0 ≤ c
      · simp [hc] at h
        split at h
        · rename_i hv heq
          simp at h; subst h
          have hle := hhi hv heq
          have : c * ((s' k : Int) - (s k : Int)) ≤ c * hv := Int.mul_le_mul_of_nonneg_left hle hc
          rw [Int.mul_sub] at this
          omega
        · simp at h
      · simp [hc] at h; subst h
        have : c * ((s' k : Int) - (s k : Int)) ≤ c * (st.bounds k).1 :=
          Int.mul_le_mul_of_nonpos_left (by omega) hlo
        rw [Int.mul_sub] at this
        omega

/-- The most a step can raise `l`. -/
def Lin.rise (l : Lin) (st : Transition) (n : Nat) : Option Int := dmax st (l.dense n) 0

theorem Lin.rise_sound (l : Lin) (st : Transition) (n : Nat) (m : Int) (hw : l.within n = true)
    (hr : l.rise st n = some m) (s s' : State) (hp : st.fires s s') : l.eval s' ≤ l.eval s + m := by
  unfold Lin.rise at hr
  have hle := dmax_ge st s s' hp.2 (l.dense n) 0 m hr
  rw [Lin.eval_dense l n s' hw, Lin.eval_dense l n s hw]
  omega

/-- The least a step can raise `l` (its fall, negated). -/
def Lin.least (l : Lin) (st : Transition) (n : Nat) : Option Int := dmin st (l.dense n) 0

theorem Lin.least_sound (l : Lin) (st : Transition) (n : Nat) (m : Int) (hw : l.within n = true)
    (hr : l.least st n = some m) (s s' : State) (hp : st.fires s s') : l.eval s + m ≤ l.eval s' := by
  unfold Lin.least at hr
  have hle := dmin_le st s s' hp.2 (l.dense n) 0 m hr
  rw [Lin.eval_dense l n s' hw, Lin.eval_dense l n s hw]
  omega

/-- A run: every step a step of the system, none a teardown. -/
def Sys.Run (sys : Sys) (r : Nat → State) : Prop :=
  ∀ i, ∃ st ∈ sys.steps, st.teardown = false ∧ st.fires (r i) (r (i + 1))

/-- Weakly fair to the steps `G` (by index): each one enabled at every
state from some point on is taken at some point after it. -/
def Sys.Fair (sys : Sys) (G : List Nat) (r : Nat → State) : Prop :=
  ∀ k ∈ G, ∀ st, sys.steps[k]? = some st → ∀ i, (∀ j, i ≤ j → st.enabled (r j)) → ∃ j, i ≤ j ∧ st.fires (r j) (r (j + 1))

/-- `require eventually(P) under fair(G)`: from every reachable state at
which the `born` facts hold (the static tower born, nothing torn down),
every run fair to `G` reaches a state where every fact of `P` holds. -/
def Sys.eventually (sys : Sys) (P : List Lin) (G : List Nat) (born : List Lin) : Prop :=
  ∀ r, sys.Reach (r 0) → (∀ b ∈ born, b.holds (r 0)) → sys.Run r → sys.Fair G r → ∃ i, ∀ p ∈ P, p.holds (r i)

/-- `require conserves(C) across G`: every step of `G` (by index) taken
from a reachable state leaves `C` where it was. -/
def Sys.conserves (sys : Sys) (C : Lin) (G : List Nat) : Prop :=
  ∀ k ∈ G, ∀ st, sys.steps[k]? = some st → ∀ s s', sys.Reach s → st.fires s s' → C.eval s' = C.eval s

/-! ## The progress certificate -/

/-- What a progress claim's certificate holds.

* `V`: the ranking, the claim's `decreases`.
* `inv`: an inductive invariant (from the start).
* `keep`: per step a run takes, per `born` fact, that the step keeps it
  (the facts hold from the run's first state on).
* `vnn`: the invariant gives `V ≥ 0`.
* `mono`: per step, that it raises `V` by at most nothing — either its
  rise is at most zero, or the invariant, the born facts and its guard
  contradict (`some c`).
* `help`: per fact `a` of `P`: a step index `h` of `G` whose rise of `V`
  is at most `−1`, a certificate per atom of its guard from the invariant,
  the born facts and `a`'s failure (`−a − 1 ≥ 0`), and per step and per
  atom of `h`'s guard that the step keeps it. -/
structure ProgressCert where
  V : Lin
  inv : InvCert
  keep : List (List FCert)
  vnn : FCert
  mono : List (Option FCert)
  help : List (Nat × List FCert × List (List FCert))
deriving DecidableEq, Repr

/-- `a`'s failure, `−a − 1 ≥ 0`. -/
def Lin.fails (a : Lin) : Lin := { terms := a.neg.terms, const := a.neg.const - 1 }

theorem foldr_const_sub (s : State) (ts : List (Nat × Int)) (k : Int) :
    ts.foldr (fun t acc => t.2 * (s t.1 : Int) + acc) (k - 1) = ts.foldr (fun t acc => t.2 * (s t.1 : Int) + acc) k - 1 := by
  induction ts with
  | nil => rfl
  | cons t ts ih => simp only [List.foldr_cons]; rw [ih]; omega

theorem Lin.fails_holds (a : Lin) (s : State) (h : ¬ a.holds s) : a.fails.holds s := by
  have hn := Lin.eval_neg a s
  have he : a.fails.eval s = a.neg.eval s - 1 := by
    simp only [Lin.fails, Lin.eval]
    exact foldr_const_sub s _ _
  unfold Lin.holds at *
  omega

/-- A step keeps every fact of `facts`, from `hyps` and its guard. -/
def keepsOk (n : Nat) (hyps : List Lin) (st : Transition) : List Lin → List FCert → Bool
  | [], [] => true
  | a :: as, c :: cs =>
    a.within n && (match a.shift st n with
      | some t => c.ok n (hyps ++ st.guard) t
      | none => false) && keepsOk n hyps st as cs
  | _, _ => false

theorem keepsOk_sound (n : Nat) (hyps : List Lin) (st : Transition) (s s' : State)
    (hh : ∀ h ∈ hyps, h.holds s) (hp : st.fires s s') :
    ∀ (as : List Lin) (cs : List FCert), keepsOk n hyps st as cs = true → ∀ a ∈ as, a.holds s' := by
  intro as
  induction as with
  | nil => intro cs _ a ha; simp at ha
  | cons a as ih =>
    intro cs h b hb
    cases cs with
    | nil => simp [keepsOk] at h
    | cons c cs =>
      simp only [keepsOk, Bool.and_eq_true] at h
      obtain ⟨⟨hw, hc⟩, hrest⟩ := h
      cases hb with
      | head =>
        cases hsh : a.shift st n with
        | none => simp [hsh] at hc
        | some t =>
          simp [hsh] at hc
          have hall : ∀ x ∈ hyps ++ st.guard, x.holds s := by
            intro x hx
            rcases List.mem_append.mp hx with hi | hg
            · exact hh x hi
            · exact hp.1 x hg
          exact Lin.shift_sound a st n t hw hsh s s' hp (FCert.sound _ _ _ _ hc s hall)
      | tail _ hb => exact ih cs hrest b hb

/-- Every step keeps every fact (a list of certificate lists per step). -/
def allKeep (n : Nat) (hyps : List Lin) (facts : List Lin) : List Transition → List (List FCert) → Bool
  | [], [] => true
  | st :: sts, cs :: css => keepsOk n hyps st facts cs && allKeep n hyps facts sts css
  | _, _ => false

theorem allKeep_mem (n : Nat) (hyps facts : List Lin) :
    ∀ (sts : List Transition) (css : List (List FCert)), allKeep n hyps facts sts css = true →
      ∀ st ∈ sts, ∃ cs, keepsOk n hyps st facts cs = true := by
  intro sts
  induction sts with
  | nil => intro css _ st h; simp at h
  | cons st sts ih =>
    intro css h st' hst
    cases css with
    | nil => simp [allKeep] at h
    | cons cs css =>
      simp only [allKeep, Bool.and_eq_true] at h
      cases hst with
      | head => exact ⟨cs, h.1⟩
      | tail _ hm => exact ih css h.2 st' hm

/-- Every step a run takes (no teardown) keeps every fact. -/
def allKeepRun (n : Nat) (hyps : List Lin) (facts : List Lin) : List Transition → List (List FCert) → Bool
  | [], [] => true
  | st :: sts, cs :: css => (st.teardown || keepsOk n hyps st facts cs) && allKeepRun n hyps facts sts css
  | _, _ => false

theorem allKeepRun_mem (n : Nat) (hyps facts : List Lin) :
    ∀ (sts : List Transition) (css : List (List FCert)), allKeepRun n hyps facts sts css = true →
      ∀ st ∈ sts, st.teardown = false → ∃ cs, keepsOk n hyps st facts cs = true := by
  intro sts
  induction sts with
  | nil => intro css _ st h; simp at h
  | cons st sts ih =>
    intro css h st' hst htd
    cases css with
    | nil => simp [allKeepRun] at h
    | cons cs css =>
      simp only [allKeepRun, Bool.and_eq_true, Bool.or_eq_true] at h
      cases hst with
      | head =>
        rcases h.1 with htd' | hk
        · simp [htd] at htd'
        · exact ⟨cs, hk⟩
      | tail _ hm => exact ih css h.2 st' hm htd

/-- Every step a run takes, but `h` itself, keeps every fact. -/
def allKeepBut (h : Transition) (n : Nat) (hyps : List Lin) (facts : List Lin) : List Transition → List (List FCert) → Bool
  | [], [] => true
  | st :: sts, cs :: css => (decide (st = h) || st.teardown || keepsOk n hyps st facts cs) && allKeepBut h n hyps facts sts css
  | _, _ => false

theorem allKeepBut_mem (h : Transition) (n : Nat) (hyps facts : List Lin) :
    ∀ (sts : List Transition) (css : List (List FCert)), allKeepBut h n hyps facts sts css = true →
      ∀ st ∈ sts, st ≠ h → st.teardown = false → ∃ cs, keepsOk n hyps st facts cs = true := by
  intro sts
  induction sts with
  | nil => intro css _ st hm; simp at hm
  | cons st sts ih =>
    intro css hok st' hst hne htd
    cases css with
    | nil => simp [allKeepBut] at hok
    | cons cs css =>
      simp only [allKeepBut, Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq] at hok
      cases hst with
      | head =>
        rcases hok.1 with (heq | htd') | hk
        · exact absurd heq hne
        · simp [htd] at htd'
        · exact ⟨cs, hk⟩
      | tail _ hm => exact ih css hok.2 st' hm hne htd

/-- Every step a run takes (no teardown) raises `V` by at most nothing, or
cannot fire from the hypotheses. -/
def monoOk (n : Nat) (hyps : List Lin) (V : Lin) : List Transition → List (Option FCert) → Bool
  | [], [] => true
  | st :: sts, c :: cs =>
    (st.teardown || match c with
      | none => match V.rise st n with
        | some m => decide (m ≤ 0)
        | none => false
      | some fc => fc.ok n (hyps ++ st.guard) Lin.absurd) && monoOk n hyps V sts cs
  | _, _ => false

theorem monoOk_mem (n : Nat) (hyps : List Lin) (V : Lin) :
    ∀ (sts : List Transition) (cs : List (Option FCert)), monoOk n hyps V sts cs = true →
      ∀ st ∈ sts, st.teardown = false →
        (∃ m, V.rise st n = some m ∧ m ≤ 0) ∨ ∃ fc : FCert, fc.ok n (hyps ++ st.guard) Lin.absurd = true := by
  intro sts
  induction sts with
  | nil => intro cs _ st h; simp at h
  | cons st sts ih =>
    intro cs h st' hst htd
    cases cs with
    | nil => simp [monoOk] at h
    | cons c cs =>
      simp only [monoOk, Bool.and_eq_true, Bool.or_eq_true] at h
      cases hst with
      | head =>
        rcases h.1 with htd' | hc
        · simp [htd] at htd'
        · cases c with
          | none =>
            left
            cases hr : V.rise st n with
            | none => simp [hr] at hc
            | some m => simp [hr] at hc; exact ⟨m, rfl, hc⟩
          | some fc => right; exact ⟨fc, hc⟩
      | tail _ hm => exact ih cs h.2 st' hm htd

/-- The help for each fact of `P`. -/
def helpOk (sys : Sys) (G : List Nat) (hyps : List Lin) (V : Lin) : List Lin → List (Nat × List FCert × List (List FCert)) → Bool
  | [], [] => true
  | a :: as, (h, gc, kc) :: hs =>
    G.contains h &&
    (match sys.steps[h]? with
      | some st =>
        (match V.rise st sys.vars with
          | some m => decide (m ≤ -1)
          | none => false)
        && implOk sys.vars (hyps ++ [a.fails]) st.guard gc
        && allKeepBut st sys.vars (hyps ++ st.guard) st.guard sys.steps kc
      | none => false) && helpOk sys G hyps V as hs
  | _, _ => false

theorem helpOk_mem (sys : Sys) (G : List Nat) (hyps : List Lin) (V : Lin) :
    ∀ (as : List Lin) (hs : List (Nat × List FCert × List (List FCert))), helpOk sys G hyps V as hs = true →
      ∀ a ∈ as, ∃ h st gc kc, h ∈ G ∧ sys.steps[h]? = some st ∧ (∃ m, V.rise st sys.vars = some m ∧ m ≤ -1)
        ∧ implOk sys.vars (hyps ++ [a.fails]) st.guard gc = true
        ∧ allKeepBut st sys.vars (hyps ++ st.guard) st.guard sys.steps kc = true := by
  intro as
  induction as with
  | nil => intro hs _ a ha; simp at ha
  | cons a as ih =>
    intro hs hok b hb
    cases hs with
    | nil => simp [helpOk] at hok
    | cons x hs =>
      obtain ⟨h, gc, kc⟩ := x
      simp only [helpOk, Bool.and_eq_true] at hok
      obtain ⟨⟨hG, hst⟩, hrest⟩ := hok
      cases hb with
      | head =>
        cases hs' : sys.steps[h]? with
        | none => simp [hs'] at hst
        | some st =>
          simp only [hs', Bool.and_eq_true] at hst
          obtain ⟨⟨hrise, himpl⟩, hkeep⟩ := hst
          cases hr : V.rise st sys.vars with
          | none => simp [hr] at hrise
          | some m =>
            simp [hr] at hrise
            exact ⟨h, st, gc, kc, by simpa using hG, hs', ⟨m, hr, hrise⟩, himpl, hkeep⟩
      | tail _ hb => exact ih hs hrest b hb

def checkEventually (sys : Sys) (P : List Lin) (G : List Nat) (born : List Lin) (c : ProgressCert) : Bool :=
  c.inv.ok sys
  && c.V.within sys.vars
  && allKeepRun sys.vars (c.inv.inv ++ born) born sys.steps c.keep
  && c.vnn.ok sys.vars c.inv.inv c.V
  && monoOk sys.vars (c.inv.inv ++ born) c.V sys.steps c.mono
  && helpOk sys G (c.inv.inv ++ born) c.V P c.help

/-- A natural-valued sequence that never rises and falls infinitely
often does not exist. -/
theorem no_infinite_descent (f : Nat → Int) (hnn : ∀ i, 0 ≤ f i) (hmono : ∀ i, f (i + 1) ≤ f i)
    (hdec : ∀ i, ∃ j, i ≤ j ∧ f (j + 1) < f j) : False := by
  have chain : ∀ i k, f (i + k) ≤ f i := by
    intro i k
    induction k with
    | zero => simp
    | succ k ih => have := hmono (i + k); rw [← Nat.add_assoc]; omega
  have below : ∀ (n : Nat) (i : Nat), f i ≤ n → False := by
    intro n
    induction n with
    | zero =>
      intro i hi
      obtain ⟨j, hij, hj⟩ := hdec i
      have := chain i (j - i)
      rw [Nat.add_sub_cancel' hij] at this
      have := hnn (j + 1)
      omega
    | succ n ih =>
      intro i hi
      obtain ⟨j, hij, hj⟩ := hdec i
      have := chain i (j - i)
      rw [Nat.add_sub_cancel' hij] at this
      exact ih (j + 1) (by omega)
  exact below (f 0).toNat 0 (by have := hnn 0; omega)

theorem Sys.run_reach (sys : Sys) (r : Nat → State) (h0 : sys.Reach (r 0)) (hrun : sys.Run r) :
    ∀ i, sys.Reach (r i) := by
  intro i
  induction i with
  | zero => exact h0
  | succ i ih =>
    obtain ⟨st, hmem, _, hf⟩ := hrun i
    exact Sys.Reach.step st hmem ih hf

theorem checkEventually_sound (sys : Sys) (P : List Lin) (G : List Nat) (born : List Lin) (c : ProgressCert)
    (h : checkEventually sys P G born c = true) : sys.eventually P G born := by
  unfold checkEventually at h
  simp only [Bool.and_eq_true] at h
  obtain ⟨⟨⟨⟨⟨hinv, hVw⟩, hkeep⟩, hvnn⟩, hmono⟩, hhelp⟩ := h
  intro r h0 hborn0 hrun hfair
  apply Classical.byContradiction
  intro hnot
  have hfail : ∀ i, ∃ a ∈ P, ¬ a.holds (r i) := by
    intro i
    apply Classical.byContradiction
    intro hno
    apply hnot
    refine ⟨i, fun p hp => ?_⟩
    apply Classical.byContradiction
    intro hp'
    exact hno ⟨p, hp, hp'⟩
  have hreach := sys.run_reach r h0 hrun
  have hinvAt : ∀ i, ∀ a ∈ c.inv.inv, a.holds (r i) := fun i => InvCert.sound sys c.inv hinv (r i) (hreach i)
  have hbornAt : ∀ i, ∀ b ∈ born, b.holds (r i) := by
    intro i
    induction i with
    | zero => exact hborn0
    | succ i ih =>
      obtain ⟨st, hmem, htd, hf⟩ := hrun i
      obtain ⟨cs, hcs⟩ := allKeepRun_mem _ _ _ _ _ hkeep st hmem htd
      have hh : ∀ x ∈ c.inv.inv ++ born, x.holds (r i) := by
        intro x hx
        rcases List.mem_append.mp hx with hi | hb
        · exact hinvAt i x hi
        · exact ih x hb
      exact keepsOk_sound _ _ st (r i) (r (i + 1)) hh hf born cs hcs
  have hyps : ∀ i, ∀ x ∈ c.inv.inv ++ born, x.holds (r i) := by
    intro i x hx
    rcases List.mem_append.mp hx with hi | hb
    · exact hinvAt i x hi
    · exact hbornAt i x hb
  have hnn : ∀ i, 0 ≤ c.V.eval (r i) := fun i => FCert.sound _ _ _ _ hvnn (r i) (hinvAt i)
  have hmon : ∀ i, c.V.eval (r (i + 1)) ≤ c.V.eval (r i) := by
    intro i
    obtain ⟨st, hmem, htd, hf⟩ := hrun i
    rcases monoOk_mem _ _ _ _ _ hmono st hmem htd with ⟨m, hm, hle⟩ | ⟨fc, hfc⟩
    · have := Lin.rise_sound c.V st sys.vars m hVw hm (r i) (r (i + 1)) hf
      omega
    · exfalso
      have hall : ∀ x ∈ c.inv.inv ++ born ++ st.guard, x.holds (r i) := by
        intro x hx
        rcases List.mem_append.mp hx with hi | hg
        · exact hyps i x hi
        · exact hf.1 x hg
      exact Lin.absurd_false _ (FCert.sound _ _ _ _ hfc (r i) hall)
  have hdec : ∀ i, ∃ j, i ≤ j ∧ c.V.eval (r (j + 1)) < c.V.eval (r j) := by
    intro i
    obtain ⟨a, ha, hna⟩ := hfail i
    obtain ⟨hix, st, gc, kc, hG, hst, ⟨m, hm, hle⟩, himpl, hkc⟩ := helpOk_mem _ _ _ _ _ _ hhelp a ha
    -- the helpful step is enabled at `i`
    have hen : st.enabled (r i) := by
      have hh : ∀ x ∈ c.inv.inv ++ born ++ [a.fails], x.holds (r i) := by
        intro x hx
        rcases List.mem_append.mp hx with hi | hf
        · exact hyps i x hi
        · simp at hf; subst hf; exact Lin.fails_holds a (r i) hna
      exact implOk_sound _ _ (r i) hh st.guard gc himpl
    -- taken at some `j ≥ i`: else it stays enabled, and fairness takes it
    have htaken : ∃ j, i ≤ j ∧ st.fires (r j) (r (j + 1)) := by
      apply Classical.byContradiction
      intro hnever
      have stays : ∀ j, i ≤ j → st.enabled (r j) := by
        intro j hij
        induction j with
        | zero => have : i = 0 := by omega
                  subst this; exact hen
        | succ j ih =>
          by_cases hji : i ≤ j
          · have hej := ih hji
            obtain ⟨m', hmem', htd', hf'⟩ := hrun j
            by_cases hm' : m' = st
            · subst hm'
              exact absurd ⟨j, hji, hf'⟩ hnever
            obtain ⟨cs, hcs⟩ := allKeepBut_mem _ _ _ _ _ _ hkc m' hmem' hm' htd'
            have hh : ∀ x ∈ c.inv.inv ++ born ++ st.guard, x.holds (r j) := by
              intro x hx
              rcases List.mem_append.mp hx with hi | hg
              · exact hyps j x hi
              · exact hej x hg
            exact keepsOk_sound _ _ m' (r j) (r (j + 1)) hh hf' st.guard cs hcs
          · have : i = j + 1 := by omega
            subst this; exact hen
      obtain ⟨j, hij, hfj⟩ := hfair hix hG st hst i stays
      exact hnever ⟨j, hij, hfj⟩
    obtain ⟨j, hij, hfj⟩ := htaken
    have := Lin.rise_sound c.V st sys.vars m hVw hm (r j) (r (j + 1)) hfj
    exact ⟨j, hij, by omega⟩
  exact no_infinite_descent (fun i => c.V.eval (r i)) hnn hmon hdec

/-! ## The conservation certificate -/

/-- Each step of `G`, in order: it moves `C` by exactly nothing, or the
invariant and its guard contradict. -/
def conservesOk (sys : Sys) (inv : List Lin) (C : Lin) : List Nat → List (Option FCert) → Bool
  | [], [] => true
  | k :: ks, c :: cs =>
    (match sys.steps[k]? with
      | some st => match c with
        | none => C.least st sys.vars == some 0 && C.rise st sys.vars == some 0
        | some fc => fc.ok sys.vars (inv ++ st.guard) Lin.absurd
      | none => true) && conservesOk sys inv C ks cs
  | _, _ => false

def checkConserves (sys : Sys) (C : Lin) (G : List Nat) (inv : InvCert) (cs : List (Option FCert)) : Bool :=
  inv.ok sys && C.within sys.vars && conservesOk sys inv.inv C G cs

theorem checkConserves_sound (sys : Sys) (C : Lin) (G : List Nat) (inv : InvCert) (cs : List (Option FCert))
    (h : checkConserves sys C G inv cs = true) : sys.conserves C G := by
  unfold checkConserves at h
  simp only [Bool.and_eq_true] at h
  obtain ⟨⟨hinv, hw⟩, hcons⟩ := h
  intro k hk st hst s s' hs hf
  have hinvs := InvCert.sound sys inv hinv s hs
  have main : ∀ (ks : List Nat) (cs : List (Option FCert)), conservesOk sys inv.inv C ks cs = true → k ∈ ks →
      C.eval s' = C.eval s := by
    intro ks
    induction ks with
    | nil => intro _ _ hm; simp at hm
    | cons k' ks ih =>
      intro cs hc hm
      cases cs with
      | nil => simp [conservesOk] at hc
      | cons c cs =>
        simp only [conservesOk, Bool.and_eq_true] at hc
        by_cases hkk : k = k'
        · subst hkk
          have hc1 := hc.1
          rw [hst] at hc1
          cases c with
          | none =>
            simp only [Bool.and_eq_true, beq_iff_eq] at hc1
            have h1 := Lin.least_sound C st sys.vars 0 hw hc1.1 s s' hf
            have h2 := Lin.rise_sound C st sys.vars 0 hw hc1.2 s s' hf
            omega
          | some fc =>
            exfalso
            have hall : ∀ x ∈ inv.inv ++ st.guard, x.holds s := by
              intro x hx
              rcases List.mem_append.mp hx with hi | hg
              · exact hinvs x hi
              · exact hf.1 x hg
            exact Lin.absurd_false _ (FCert.sound _ _ _ _ hc1 s hall)
        · have : k ∈ ks := by
            cases hm with
            | head => exact absurd rfl hkk
            | tail _ h => exact h
          exact ih cs hc.2 this
  exact main G cs hcons hk

end HaleCore
