/- Linked backend preservation for quantized buffer transfers,
   read-only memory-mapped weights, optional external accelerators,
   and multi-stage quantized pipelines.

   `MeetsRW` strengthens `Tree.Meets` by confining every `.store`
   along every execution path of the linked code to `Wset` (the output
   array port), while `.load` may read any declared array in `R`.

   `LinkedRun` packages `Carries`-level functional equivalence and
   `MeetsRW`-level write confinement over an abstract target invocation
   context (`Env` on 64-bit native targets; linear-memory call state on
   Wasm32) so the same preservation theorems serve both targets. -/
namespace HaleTrace.Quantized
open HaleCore HaleCore.Ownership HaleIR HaleIR.Buffer HaleIR.Buffer.Source
open HaleIR.Buffer.LittleEndian HaleTrace HaleTrace.Arrays

/-- Execution of `t` where loads stay in `R`, stores stay in `Wset`, and
    quiet runtime calls preserve `R`. -/
def MeetsRW (R Wset : HaleTrace.W → Prop) (quiet : List Int) (sp : Nat)
    (post : HaleTrace.W → Heap → Prop) :
    Tree → Env → Nat → (Nat → Nat) → Heap → Prop
  | .ret v, e, _, w, m => post (v.eval sp w e) m
  | .halt, _, _, _, _ => False
  | .stuck _, _, _, _, _ => False
  | .branch c y n, e, site, w, m =>
    if c.holds sp w e then MeetsRW R Wset quiet sp post y e site w m
    else MeetsRW R Wset quiet sp post n e site w m
  | .step (.load a n) rest, e, site, w, m =>
    Covers R (a.eval sp w e) n ∧
    MeetsRW R Wset quiet sp post rest (e.answer site (m.load (a.eval sp w e) n)) (site + 1)
      (fun s => if s = site then n else w s) m
  | .step (.store a n v) rest, e, site, w, m =>
    Covers Wset (a.eval sp w e) n ∧
    MeetsRW R Wset quiet sp post rest e (site + 1) (fun s => if s = site then 8 else w s)
      (m.store (a.eval sp w e) n (v.eval sp w e))
  | .step (.call t _ _) rest, e, site, w, m =>
    t ∈ quiet ∧ ∀ x m', Agree R m' m →
      MeetsRW R Wset quiet sp post rest (e.answer site x) (site + 1)
        (fun s => if s = site then 8 else w s) m'

theorem MeetsRW.mono {R Wset : HaleTrace.W → Prop} {quiet : List Int} {sp : Nat}
    {p q : HaleTrace.W → Heap → Prop} (h : ∀ x m, p x m → q x m) :
    ∀ {t : Tree} {e : Env} {site : Nat} {w : Nat → Nat} {m : Heap},
      MeetsRW R Wset quiet sp p t e site w m → MeetsRW R Wset quiet sp q t e site w m := by
  intro t
  induction t with
  | ret v => intro _ _ _ _ got; exact h _ _ got
  | halt | stuck => intro _ _ _ _ got; exact got
  | branch c y n ihy ihn =>
    intro e site w m got
    simp only [MeetsRW] at got ⊢
    split at got <;> rename_i eq <;> simp only [eq, ite_true, ite_false, Bool.false_eq_true]
    · exact ihy got
    · exact ihn got
  | step ev rest ih =>
    intro e site w m got
    cases ev with
    | load a n => exact ⟨got.1, ih got.2⟩
    | store a n v => exact ⟨got.1, ih got.2⟩
    | call t args passed => exact ⟨got.1, fun x m' same => ih (got.2 x m' same)⟩

theorem MeetsRW.frame {R₁ R₂ Wset : HaleTrace.W → Prop} {quiet : List Int} {sp : Nat}
    {p : HaleTrace.W → Heap → Prop} (hsub : ∀ a, R₁ a → R₂ a) :
    ∀ {t : Tree} {e : Env} {site : Nat} {w : Nat → Nat} {m : Heap},
      MeetsRW R₁ Wset quiet sp p t e site w m →
      MeetsRW R₂ Wset quiet sp
        (fun x last => p x last ∧ ∀ a, R₂ a → ¬ Wset a → last a = m a)
        t e site w m := by
  intro t
  induction t with
  | ret v =>
    intro e site w m got
    exact ⟨got, fun _ _ _ => rfl⟩
  | halt | stuck =>
    intro _ _ _ _ got
    exact got
  | branch c y n ihy ihn =>
    intro e site w m got
    simp only [MeetsRW] at got ⊢
    split at got <;> rename_i eq <;> simp only [eq, ite_true, ite_false, Bool.false_eq_true]
    · exact ihy got
    · exact ihn got
  | step ev rest ih =>
    intro e site w m got
    cases ev with
    | load a n =>
      exact ⟨fun i hi => hsub _ (got.1 i hi), ih got.2⟩
    | store a n v =>
      refine ⟨got.1, (ih got.2).mono ?_⟩
      intro x last ⟨hp, hkeep⟩
      refine ⟨hp, fun b hR2 hnotW => (hkeep b hR2 hnotW).trans ?_⟩
      unfold Heap.store
      split
      · rename_i hlt
        exfalso
        have hw := got.1 (b - a.eval sp w e).toNat hlt
        rw [BitVec.ofNat_toNat, BitVec.setWidth_eq, BitVec.add_comm, BitVec.sub_add_cancel] at hw
        exact hnotW hw
      · rfl
    | call fn args passed =>
      refine ⟨got.1, fun x m' same₂ => ?_⟩
      have same₁ : Agree R₁ m' m := fun b hb => same₂ b (hsub b hb)
      refine (ih (got.2 x m' same₁)).mono ?_
      intro y last ⟨hp, hkeep⟩
      exact ⟨hp, fun b hR2 hnotW => (hkeep b hR2 hnotW).trans (same₂ b hR2)⟩

theorem MeetsRW.congr {R Wset : HaleTrace.W → Prop} {quiet : List Int} {sp : Nat}
    {p : HaleTrace.W → Heap → Prop} :
    ∀ {t : Tree} {e : Env} {site : Nat} {w : Nat → Nat} {m₁ m₂ : Heap},
      Agree R m₁ m₂ →
      MeetsRW R Wset quiet sp p t e site w m₂ →
      MeetsRW R Wset quiet sp
        (fun x last₁ => ∃ last₂, Agree R last₁ last₂ ∧ p x last₂)
        t e site w m₁ := by
  intro t
  induction t with
  | ret v =>
    intro e site w m₁ m₂ same got
    exact ⟨m₂, same, got⟩
  | halt | stuck =>
    intro _ _ _ _ _ _ got
    exact got
  | branch c y n ihy ihn =>
    intro e site w m₁ m₂ same got
    simp only [MeetsRW] at got ⊢
    split at got <;> rename_i eq <;> simp only [eq, ite_true, ite_false, Bool.false_eq_true]
    · exact ihy same got
    · exact ihn same got
  | step ev rest ih =>
    intro e site w m₁ m₂ same got
    cases ev with
    | load a n =>
      refine ⟨got.1, ?_⟩
      rw [same.load got.1]
      exact ih same got.2
    | store a n v =>
      exact ⟨got.1, ih (same.store _ _ _) got.2⟩
    | call fn args passed =>
      refine ⟨got.1, fun x m₁' same' => ?_⟩
      have same₂ : Agree R m₁' m₂ := fun b hb => (same' b hb).trans (same b hb)
      exact ih (fun _ _ => rfl) (got.2 x m₁' same₂)

theorem meets_and_meetsRW {R Wset : HaleTrace.W → Prop} {quiet : List Int} {sp : Nat}
    {p q : HaleTrace.W → Heap → Prop} :
    ∀ {t : Tree} {e : Env} {site : Nat} {w : Nat → Nat} {m : Heap},
      t.Meets R quiet sp p e site w m →
      MeetsRW R Wset quiet sp q t e site w m →
      MeetsRW R Wset quiet sp (fun x last => p x last ∧ q x last) t e site w m := by
  intro t
  induction t with
  | ret v =>
    intro e site w m h1 h2
    exact ⟨h1, h2⟩
  | halt | stuck =>
    intro _ _ _ _ h1 _
    exact h1
  | branch c y n ihy ihn =>
    intro e site w m h1 h2
    simp only [Tree.Meets, MeetsRW] at h1 h2 ⊢
    split at h1 <;> rename_i eq <;> simp only [eq, ite_true, ite_false, Bool.false_eq_true] at h2 ⊢
    · exact ihy h1 h2
    · exact ihn h1 h2
  | step ev rest ih =>
    intro e site w m h1 h2
    cases ev with
    | load a n => exact ⟨h2.1, ih h1.2 h2.2⟩
    | store a n v => exact ⟨h2.1, ih h1.2 h2.2⟩
    | call fn args passed =>
      exact ⟨h2.1, fun x m' same => ih (h1.2 x m' same) (h2.2 x m' same)⟩

/-- Keep only `outPort`'s declared array width, masking all other ports to `none`. -/
def onlyPort : List (Option Nat) → Nat → List (Option Nat)
  | [], _ => []
  | w :: ws, 0 => w :: ws.map (fun _ => none)
  | _ :: ws, p + 1 => none :: onlyPort ws p

theorem onlyPort_self (widths : List (Option Nat)) :
    ∀ (outPort : Nat), (onlyPort widths outPort)[outPort]? = widths[outPort]? := by
  induction widths with
  | nil => intro outPort; cases outPort <;> simp [onlyPort]
  | cons w ws ih =>
    intro outPort
    cases outPort with
    | zero => simp [onlyPort]
    | succ out => simp [onlyPort, ih out]

theorem onlyPort_getElem? (widths : List (Option Nat)) :
    ∀ (outPort p n : Nat),
      (onlyPort widths outPort)[p]? = some (some n) ↔
        p = outPort ∧ widths[outPort]? = some (some n) := by
  induction widths with
  | nil =>
    intro outPort p n
    cases outPort <;> simp [onlyPort]
  | cons w ws ih =>
    intro outPort p n
    cases outPort with
    | zero =>
      cases p with
      | zero => simp [onlyPort]
      | succ k =>
        simp only [onlyPort, List.getElem?_cons_succ, List.getElem?_map, Nat.succ_ne_zero,
          false_and, iff_false]
        cases ws[k]? <;> simp
    | succ out =>
      cases p with
      | zero => simp [onlyPort]
      | succ k =>
        simp only [onlyPort, List.getElem?_cons_succ, ih out k n, Nat.succ.injEq]

theorem onlyPort_declared {widths : List (Option Nat)} {outPort : Nat} {v : View} {a : HaleTrace.W}
    (h : Declared (onlyPort widths outPort) v a) : Declared widths v a := by
  obtain ⟨p, n, hp, hlt⟩ := h
  obtain ⟨rfl, hout⟩ := (onlyPort_getElem? widths outPort p n).mp hp
  exact ⟨p, n, hout, hlt⟩

/-! ### Decidable write-confinement check for `MeetsRW` -/

private abbrev RestOut := Term → Path → List Term → Option (List Condition)

private def checkCodeOut (widths : List (Option Nat)) (outPort : Nat) (at_ : Nat → Nat) :
    {n : Nat} → Code n → (Fin n → Term) → Path → List Term → Option (List Nat) →
    RestOut → Option (List Condition)
  | _, .pure body, env, s, outs, rest, k =>
    if rest.isSome then none else do k (← ofWord env body.project) s outs
  | _, .range lo hi inclusive next, env, s, outs, rest, k =>
    let stop := if inclusive then hi + 1 else hi
    if rest.isSome then none else
      checkCodeOut widths outPort at_ next env s outs (some (List.range' lo (stop - lo))) k
  | _, .iteration next, env, s, outs, rest, k =>
    match rest with
    | some (j :: js) =>
      checkCodeOut widths outPort at_ next
        (Program.extend env (.lit (BitVec.ofNat 64 j).toNat)) s outs (some js) k
    | _ => none
  | _, .done next, env, s, outs, rest, k =>
    match rest with
    | some [] => checkCodeOut widths outPort at_ next env s outs none k
    | _ => none
  | _, .save x next, env, s, outs, rest, k => do
    (← ofWord env x).force fun x =>
      checkCodeOut widths outPort at_ next (Program.extend env x) s outs rest k
  | _, .load p i next, env, s, outs, rest, k => do
    let i ← ofWord env i
    i.force fun i =>
    let r := (s.visit (element at_ p i)).read (element at_ p i)
    r.1.force fun x => r.2.force fun u =>
      return bound s.tests i (widths[p]?.join.getD 0) ++
        (← checkCodeOut widths outPort at_ next (Program.extend env x) u outs rest k)
  | _, .store p i x next, env, s, outs, rest, k =>
    if p = outPort then do
      let i ← ofWord env i
      let x ← ofWord env x
      i.force fun i => x.force fun x =>
      let addr := element at_ outPort i
      ((s.visit addr).write addr x).force fun u =>
        return bound s.tests i (widths[outPort]?.join.getD 0) ++
          (← checkCodeOut widths outPort at_ next env u (addr :: outs) rest k)
    else none
  | _, .call (k := j) _ body args next, env, s, outs, rest, k =>
    if (List.finRange j).all fun i => (ofWord env (args i)).isSome then
      checkCodeOut widths outPort at_ body (fun i => (ofWord env (args i)).getD (.lit 0))
        s outs none fun y u outs' =>
          checkCodeOut widths outPort at_ next (Program.extend env y) u outs' rest k
    else none
  | _, .branch p yes no, env, s, outs, rest, k => do
    let .test r a b ← ofExpr env p | none
    a.force fun a => b.force fun b =>
    let t : Test := ⟨8, a, b, r⟩
    return (← possible ((t, true) :: s.tests)
        (checkCodeOut widths outPort at_ yes env {s with tests := (t, true) :: s.tests} outs rest k)) ++
      (← possible ((t, false) :: s.tests)
        (checkCodeOut widths outPort at_ no env {s with tests := (t, false) :: s.tests} outs rest k))

private def checkTreeOut (quiet : List Int) :
    Tree → (Nat → Option Term) → Nat → Path → List Term → Option (List Condition)
  | .ret _, _, _, _, _ => some []
  | .halt, _, _, s, _ => some [⟨s.tests, .never⟩]
  | .stuck _, _, _, s, _ => some [⟨s.tests, .never⟩]
  | .branch t yes no, σ, site, s, outs => do
    let a ← t.a.over σ
    let b ← t.b.over σ
    a.force fun a => b.force fun b =>
    let t := {t with a, b}
    return (← possible ((t, true) :: s.tests)
        (checkTreeOut quiet yes σ site {s with tests := (t, true) :: s.tests} outs)) ++
      (← possible ((t, false) :: s.tests)
        (checkTreeOut quiet no σ site {s with tests := (t, false) :: s.tests} outs))
  | .step (.load a n) rest, σ, site, s, outs =>
    if n ≤ 8 then do
      let a ← a.place s.tests σ
      a.force fun a =>
      let r := s.read a
      if s.inside a then
        r.1.force fun v => r.2.force fun u =>
          checkTreeOut quiet rest (note σ site (some (v.low n))) (site + 1) u outs
      else none
    else none
  | .step (.store a n v) rest, σ, site, s, outs =>
    if n = 8 then do
      let a ← a.place s.tests σ
      let v ← v.over σ
      a.force fun a => v.force fun v =>
      if ({s with places := outs} : Path).inside a then
        (s.write a v).force fun u =>
          checkTreeOut quiet rest (note σ site none) (site + 1) u outs
      else none
    else none
  | .step (.call t _ _) rest, σ, site, s, outs =>
    if t ∈ quiet then checkTreeOut quiet rest (note σ site none) (site + 1) s outs else none

private def OutsOn (Wset : HaleTrace.W → Prop) (s : Path) (outs : List Term)
    (reg : Nat → HaleTrace.W) (m : Heap) : Prop :=
  ∀ q ∈ outs, q.within s.reads.length = true ∧ Covers Wset (s.word reg m q) 8

private theorem OutsOn.keep {Wset : HaleTrace.W → Prop} {s u : Path} {outs : List Term}
    {reg : Nat → HaleTrace.W} {m : Heap}
    (h : OutsOn Wset s outs reg m) (ext : Extends s.reads u.reads) :
    OutsOn Wset u outs reg m :=
  fun q hq => ⟨within_mono ext.length (h q hq).1, by
    rw [Path.word_keep ext m (h q hq).1]
    exact (h q hq).2⟩

private def EnvWithin {n : Nat} (env : Fin n → Term) (len : Nat) : Prop :=
  ∀ i, (env i).within len = true

private theorem EnvWithin.keep {n : Nat} {env : Fin n → Term} {s u : Path}
    (h : EnvWithin env s.reads.length) (ext : Extends s.reads u.reads) :
    EnvWithin env u.reads.length :=
  fun i => within_mono ext.length (h i)

private theorem EnvWithin.extend {n : Nat} {env : Fin n → Term} {len : Nat}
    (h : EnvWithin env len) {t : Term} (ht : t.within len = true) :
    EnvWithin (Program.extend env t) len := by
  intro i
  unfold Program.extend
  split
  · exact h _
  · exact ht

private theorem EnvWithin.envOn {n : Nat} {env : Fin n → Term} {s : Path}
    {reg : Nat → HaleTrace.W} {m : Heap} (h : EnvWithin env s.reads.length) :
    Env.On env (fun i => s.word reg m (env i)) s reg m :=
  fun i => ⟨h i, rfl⟩

private def EndedOut (R Wset : HaleTrace.W → Prop) (reg : Nat → HaleTrace.W) (m : Heap)
    (s : Path) (k : RestOut) : Prop :=
  ∃ (u : Path) (outs' : List Term) (t : Term) (cs : List Condition),
    k t u outs' = some cs ∧ Holds cs ∧
    u.On R reg m ∧
    OutsOn Wset u outs' reg m ∧
    Extends s.reads u.reads ∧
    t.within u.reads.length = true

private theorem EndedOut.earlier {R Wset : HaleTrace.W → Prop} {reg : Nat → HaleTrace.W}
    {m : Heap} {s u : Path} {k : RestOut} (ext : Extends s.reads u.reads)
    (h : EndedOut R Wset reg m u k) : EndedOut R Wset reg m s k := by
  obtain ⟨v, outs', t, cs, a, b, c, d, e, f⟩ := h
  exact ⟨v, outs', t, cs, a, b, c, d, ext.trans e, f⟩

private theorem checkCodeOut_sound (widths : List (Option Nat)) (outPort : Nat)
    (at_ : Nat → Nat) (v : View) {reg : Nat → HaleTrace.W} {m : Heap}
    (placed : ∀ p, v.base p = reg (at_ p)) :
    ∀ {n : Nat} (code : Code n) (env : Fin n → Term) (s : Path) (outs : List Term)
      (rest : Option (List Nat)) (k : RestOut) (cs : List Condition),
      checkCodeOut widths outPort at_ code env s outs rest k = some cs →
      Holds cs →
      s.On (Declared widths v) reg m →
      OutsOn (Declared (onlyPort widths outPort) v) s outs reg m →
      EnvWithin env s.reads.length →
      EndedOut (Declared widths v) (Declared (onlyPort widths outPort) v) reg m s k := by
  intro n code
  induction code with
  | pure body =>
    intro env s outs rest k cs h ok onR onW known
    cases rest with
    | some _ => simp [checkCodeOut] at h
    | none =>
      cases hx : ofWord env body.project with
      | none => simp [checkCodeOut, hx] at h
      | some u =>
        simp only [checkCodeOut, Option.isSome_none, Bool.false_eq_true, ite_false, hx,
          Option.bind_eq_bind, Option.bind_some] at h
        obtain ⟨small, _⟩ :=
          ofWord_word (reg := reg) (c := oracle reg m s.reads) (known.envOn (reg := reg) (m := m)) _ _ hx
        exact ⟨s, outs, u, cs, h, ok, onR, onW, .refl _, small⟩
  | range lo hi inclusive next ih =>
    intro env s outs rest k cs h ok onR onW known
    cases rest with
    | some _ => simp [checkCodeOut] at h
    | none =>
      simp only [checkCodeOut, Option.isSome_none, Bool.false_eq_true, ite_false] at h
      exact ih env s outs _ k cs h ok onR onW known
  | iteration next ih =>
    intro env s outs rest k cs h ok onR onW known
    match rest, h with
    | some (j :: js), h =>
      simp only [checkCodeOut] at h
      exact ih _ s outs (some js) k cs h ok onR onW (known.extend rfl)
    | some [], h => simp [checkCodeOut] at h
    | none, h => simp [checkCodeOut] at h
  | done next ih =>
    intro env s outs rest k cs h ok onR onW known
    match rest, h with
    | some [], h => exact ih env s outs none k cs h ok onR onW known
    | some (_ :: _), h => simp [checkCodeOut] at h
    | none, h => simp [checkCodeOut] at h
  | save x next ih =>
    intro env s outs rest k cs h ok onR onW known
    cases hx : ofWord env x with
    | none => simp [checkCodeOut, hx] at h
    | some u =>
      simp only [checkCodeOut, Term.force_eq, hx, Option.bind_eq_bind, Option.bind_some] at h
      obtain ⟨small, _⟩ :=
        ofWord_word (reg := reg) (c := oracle reg m s.reads) (known.envOn (reg := reg) (m := m)) _ _ hx
      exact ih _ s outs rest k cs h ok onR onW (known.extend small)
  | load p i next ih =>
    intro env s outs rest k cs h ok onR onW known
    cases hi : ofWord env i with
    | none => simp [checkCodeOut, hi] at h
    | some j =>
      simp only [checkCodeOut, Term.force_eq, Path.force_eq, hi, Option.bind_eq_bind,
        Option.bind_some, Option.pure_def] at h
      obtain ⟨small, _⟩ :=
        ofWord_word (reg := reg) (c := oracle reg m s.reads) (known.envOn (reg := reg) (m := m)) _ _ hi
      have near : (element at_ p j).within s.reads.length = true := by
        simp [element, Term.within, small]
      cases hn : checkCodeOut widths outPort at_ next
          (Program.extend env ((s.visit (element at_ p j)).read (element at_ p j)).1)
          ((s.visit (element at_ p j)).read (element at_ p j)).2 outs rest k with
      | none => simp [hn] at h
      | some more =>
        simp only [hn, Option.bind_some, Option.some.injEq] at h
        subst h
        obtain ⟨lo, hi'⟩ := bound_word ok.append.1 onR.taken
        change 0 ≤ (s.word reg m j).toInt at lo
        change (s.word reg m j).toInt < ↑(widths[p]?.join.getD 0) at hi'
        have there : v.base p + BitVec.ofNat 64 (8 * (s.word reg m j).toInt.toNat) =
            s.word reg m (element at_ p j) := by
          rw [element_address lo, placed]; rfl
        have onR1 := onR.visit near (by rw [← there]; exact declared_covers (by omega))
        obtain ⟨onR2, ext, small', _, _⟩ := onR1.read near
        exact (ih _ _ outs rest k more hn ok.append.2 onR2 (onW.keep ext)
          ((known.keep ext).extend small')).earlier ext
  | store p i x next ih =>
    intro env s outs rest k cs h ok onR onW known
    by_cases hp : p = outPort
    case neg => simp [checkCodeOut, hp] at h
    subst hp
    cases hi : ofWord env i with
    | none => simp [checkCodeOut, hi] at h
    | some j =>
      cases hx : ofWord env x with
      | none => simp [checkCodeOut, hi, hx] at h
      | some u =>
        simp only [checkCodeOut, ite_true, Term.force_eq, Path.force_eq, hi, hx,
          Option.bind_eq_bind, Option.bind_some, Option.pure_def] at h
        obtain ⟨small, _⟩ :=
          ofWord_word (reg := reg) (c := oracle reg m s.reads) (known.envOn (reg := reg) (m := m)) _ _ hi
        obtain ⟨small', _⟩ :=
          ofWord_word (reg := reg) (c := oracle reg m s.reads) (known.envOn (reg := reg) (m := m)) _ _ hx
        have near : (element at_ p j).within s.reads.length = true := by
          simp [element, Term.within, small]
        cases hn : checkCodeOut widths p at_ next env
            ((s.visit (element at_ p j)).write (element at_ p j) u)
            (element at_ p j :: outs) rest k with
        | none => simp [hn] at h
        | some more =>
          simp only [hn, Option.bind_some, Option.some.injEq] at h
          subst h
          obtain ⟨lo, hi'⟩ := bound_word ok.append.1 onR.taken
          change 0 ≤ (s.word reg m j).toInt at lo
          change (s.word reg m j).toInt < ↑(widths[p]?.join.getD 0) at hi'
          have there : v.base p + BitVec.ofNat 64 (8 * (s.word reg m j).toInt.toNat) =
              s.word reg m (element at_ p j) := by
            rw [element_address lo, placed]; rfl
          have covR : Covers (Declared widths v) (s.word reg m (element at_ p j)) 8 := by
            rw [← there]; exact declared_covers (by omega)
          have covW : Covers (Declared (onlyPort widths p) v) (s.word reg m (element at_ p j)) 8 := by
            rw [← there]
            apply declared_covers
            rw [onlyPort_self]
            omega
          obtain ⟨onR2, _⟩ := (onR.visit near covR).write near small'
          have onW2 : OutsOn (Declared (onlyPort widths p) v)
              ((s.visit (element at_ p j)).write (element at_ p j) u)
              (element at_ p j :: outs) reg m := by
            intro q hq
            rcases List.mem_cons.mp hq with rfl | hq
            · exact ⟨near, covW⟩
            · exact onW q hq
          exact ih env ((s.visit (element at_ p j)).write (element at_ p j) u)
            (element at_ p j :: outs) rest k more hn ok.append.2 onR2 onW2 known
  | call fn body args next inner outer =>
    intro env s outs rest k cs h ok onR onW known
    simp only [checkCodeOut] at h
    split at h
    · rename_i all
      have each : ∀ i, ∃ u, ofWord env (args i) = some u := fun i =>
        Option.isSome_iff_exists.mp (List.all_eq_true.mp all i (List.mem_finRange i))
      obtain ⟨u, outs', t, more, go, ok', onR', onW', ext, small⟩ :=
        inner _ s outs none _ cs h ok onR onW (by
          intro i
          obtain ⟨u, hu⟩ := each i
          simp only [hu, Option.getD_some]
          exact (ofWord_word (reg := reg) (c := oracle reg m s.reads)
            (known.envOn (reg := reg) (m := m)) _ _ hu).1)
      exact (outer _ u outs' rest k more go ok' onR' onW'
        ((known.keep ext).extend small)).earlier ext
    · cases h
  | branch p yes no ihy ihn =>
    intro env s outs rest k cs h ok onR onW known
    unfold checkCodeOut at h
    cases hp : ofExpr env p with
    | none => rw [hp] at h; cases h
    | some f =>
      cases f with
      | lit | no | both | either => rw [hp] at h; cases h
      | test r a b =>
        obtain ⟨small, _⟩ :=
          ofExpr_is (reg := reg) (c := oracle reg m s.reads) (known.envOn (reg := reg) (m := m)) p (.test r a b) hp
        simp only [Flag.within, Bool.and_eq_true] at small
        obtain ⟨pa, pb⟩ := small
        simp only [Term.force_eq, hp, Option.bind_eq_bind, Option.bind_some,
          Option.pure_def] at h
        let tst : Test := ⟨8, a, b, r⟩
        have next : ∀ w, tst.word reg (oracle reg m s.reads) = w →
            Path.On (Declared widths v) {s with tests := (tst, w) :: s.tests} reg m := by
          intro w hv
          refine ⟨⟨onR.good.ordered, onR.good.cells⟩, ?_, ⟨hv, onR.taken⟩, onR.places⟩
          intro q hq
          rcases List.mem_cons.mp hq with rfl | hq
          · simp [Test.within, tst, pa, pb]
          · exact onR.tests q hq
        cases hy : possible ((⟨8, a, b, r⟩, true) :: s.tests)
            (checkCodeOut widths outPort at_ yes env {s with tests := (⟨8, a, b, r⟩, true) :: s.tests} outs rest k) with
        | none => simp [hy] at h
        | some ys =>
          cases hn : possible ((⟨8, a, b, r⟩, false) :: s.tests)
              (checkCodeOut widths outPort at_ no env {s with tests := (⟨8, a, b, r⟩, false) :: s.tests} outs rest k) with
          | none => simp [hy, hn] at h
          | some ns =>
            simp only [hy, hn, Option.bind_some, Option.some.injEq] at h
            subst h
            cases hv : tst.word reg (oracle reg m s.reads) with
            | true =>
              exact ihy env {s with tests := (tst, true) :: s.tests} outs rest k _
                (possible_some hy (next _ hv).taken) ok.append.1 (next _ hv) onW known
            | false =>
              exact ihn env {s with tests := (tst, false) :: s.tests} outs rest k _
                (possible_some hn (next _ hv).taken) ok.append.2 (next _ hv) onW known

private theorem checkTreeOut_meetsRW (R Wset : HaleTrace.W → Prop) (quiet : List Int)
    (sp : Nat) (m : Heap) :
    ∀ (t : Tree) (σ : Nat → Option Term) (site : Nat) (s : Path) (outs : List Term)
      (e : Env) (w : Nat → Nat) (now : Heap) (cs : List Condition),
      checkTreeOut quiet t σ site s outs = some cs →
      Holds cs →
      s.On R e.reg m →
      OutsOn Wset s outs e.reg m →
      Agree R now (s.heap e.reg m) →
      (∀ i u, σ i = some u → u.within s.reads.length = true ∧
        s.word e.reg m u = e.oracle i &&& mask (w i)) →
      MeetsRW R Wset quiet sp (fun _ _ => True) t e site w now := by
  intro t
  induction t with
  | ret _ =>
    intro _ _ _ _ _ _ _ _ _ _ _ _ _ _
    exact True.intro
  | halt | stuck _ =>
    intro σ site s outs e w now cs h ok onR _ _ _
    simp only [checkTreeOut, Option.some.injEq] at h
    subst h
    exact (ok.1 e.reg _ onR.taken).elim
  | branch t yes no ihy ihn =>
    intro σ site s outs e w now cs h ok onR onW near known
    cases ha : t.a.over σ with
    | none => simp [checkTreeOut, Term.force_eq, ha] at h
    | some a =>
      cases hb : t.b.over σ with
      | none => simp [checkTreeOut, Term.force_eq, ha, hb] at h
      | some b =>
        simp only [checkTreeOut, Term.force_eq, ha, hb, Option.bind_eq_bind, Option.bind_some,
          Option.pure_def] at h
        obtain ⟨pa, qa⟩ := Term.over_word (sp := sp) known ha
        obtain ⟨pb, qb⟩ := Term.over_word (sp := sp) known hb
        have same : Test.word e.reg (oracle e.reg m s.reads) {t with a, b} = t.holds sp w e := by
          simp only [Test.word, Test.holds, qa, qb]
        have next : ∀ v, t.holds sp w e = v →
            Path.On R {s with tests := ({t with a, b}, v) :: s.tests} e.reg m := by
          intro v hv
          refine ⟨⟨onR.good.ordered, onR.good.cells⟩, ?_, ⟨same.trans hv, onR.taken⟩, onR.places⟩
          intro p hp
          rcases List.mem_cons.mp hp with rfl | hp
          · simp [Test.within, pa, pb]
          · exact onR.tests p hp
        cases hy : possible (({t with a, b}, true) :: s.tests)
            (checkTreeOut quiet yes σ site {s with tests := ({t with a, b}, true) :: s.tests} outs) with
        | none => simp [hy] at h
        | some ys =>
          cases hn : possible (({t with a, b}, false) :: s.tests)
              (checkTreeOut quiet no σ site {s with tests := ({t with a, b}, false) :: s.tests} outs) with
          | none => simp [hy, hn] at h
          | some ns =>
            simp only [hy, hn, Option.bind_some, Option.some.injEq] at h
            subst h
            cases hv : t.holds sp w e with
            | true =>
              simp only [MeetsRW, hv, ite_true]
              exact ihy _ _ {s with tests := ({t with a, b}, true) :: s.tests} outs e w now _
                (possible_some hy (next _ hv).taken) ok.append.1 (next _ hv) onW near known
            | false =>
              simp only [MeetsRW, hv, Bool.false_eq_true, ite_false]
              exact ihn _ _ {s with tests := ({t with a, b}, false) :: s.tests} outs e w now _
                (possible_some hn (next _ hv).taken) ok.append.2 (next _ hv) onW near known
  | step ev rest ih =>
    intro σ site s outs e w now cs h ok onR onW near known
    cases ev with
    | load a n =>
      by_cases le : n ≤ 8
      case neg => simp [checkTreeOut, le] at h
      cases ha : a.place s.tests σ with
      | none => simp [checkTreeOut, le, ha] at h
      | some a' =>
        cases inn : s.inside a' with
        | false => simp [checkTreeOut, Term.force_eq, le, ha, inn] at h
        | true =>
          simp only [checkTreeOut, Term.force_eq, Path.force_eq, le, ite_true, ha, inn,
            Option.bind_eq_bind, Option.bind_some] at h
          obtain ⟨pa, qa⟩ := Term.place_word (sp := sp) onR.taken known ha
          obtain ⟨onR', ext, small, heap, value⟩ := onR.read pa
          have there : Covers R (a.eval sp w e) 8 := by rw [← qa]; exact onR.inside inn
          have seen : now.load (a.eval sp w e) n = (s.heap e.reg m).load (a.eval sp w e) n :=
            near.load (there.fewer le)
          simp only [MeetsRW]
          refine ⟨there.fewer le, ?_⟩
          rw [seen]
          refine ih _ _ _ outs (e.answer site ((s.heap e.reg m).load (a.eval sp w e) n))
            (fun i => if i = site then n else w i) now _ h ok onR' (onW.keep ext)
            (Eq.mpr (congrArg (Agree R now) heap) near) ?_
          intro i u hu
          by_cases here : i = site
          · subst here
            simp only [note, ite_true, Option.some.injEq] at hu
            subst hu
            have value' : (s.read a').2.word e.reg m (s.read a').1 =
                (s.heap e.reg m).load (a.eval sp w e) 8 := by rw [value]; congr 1
            simp only [Env.answer, ite_true]
            by_cases full : n = 8
            · subst full
              simp only [Term.low, ite_true]
              exact ⟨small, by rw [mask_eight]; exact value'⟩
            · have lt : n < 8 := by omega
              simp only [Term.low, full, ite_false]
              refine ⟨by simp [Term.within, small], ?_⟩
              rw [mask_narrow lt, load_narrow _ _ lt, BitVec.and_assoc, BitVec.and_self, ← value']
              rfl
          · simp only [note, here, ite_false] at hu
            obtain ⟨p, q⟩ := known i u hu
            refine ⟨within_mono ext.length p, ?_⟩
            simp only [Env.answer, here, ite_false]
            rw [← q]
            exact Path.word_keep ext m p
    | store a n v =>
      by_cases eq : n = 8
      case neg => simp [checkTreeOut, eq] at h
      subst eq
      cases ha : a.place s.tests σ with
      | none => simp [checkTreeOut, ha] at h
      | some a' =>
        cases hv : v.over σ with
        | none => simp [checkTreeOut, ha, hv] at h
        | some v' =>
          cases inn : ({s with places := outs} : Path).inside a' with
          | false => simp [checkTreeOut, Term.force_eq, ha, hv, inn] at h
          | true =>
            simp only [checkTreeOut, Term.force_eq, Path.force_eq, ite_true, ha, hv, inn,
              Option.bind_eq_bind, Option.bind_some] at h
            obtain ⟨pa, qa⟩ := Term.place_word (sp := sp) onR.taken known ha
            obtain ⟨pv, qv⟩ := Term.over_word (sp := sp) known hv
            obtain ⟨onR', heap⟩ := onR.write pa pv
            have pathW : ({s with places := outs} : Path).On Wset e.reg m :=
              ⟨⟨onR.good.ordered, onR.good.cells⟩, onR.tests, onR.taken, onW⟩
            have covW : Covers Wset (a.eval sp w e) 8 := by
              rw [← qa]
              exact pathW.inside inn
            simp only [MeetsRW]
            refine ⟨covW, ?_⟩
            have heq : (s.heap e.reg m).store (a.eval sp w e) 8 (v.eval sp w e) =
                (s.write a' v').heap e.reg m := by rw [heap, ← qa, ← qv]; rfl
            refine ih _ _ (s.write a' v') outs e _ _ _ h ok onR' onW
              (heq ▸ near.store _ _ _) ?_
            intro i u hu
            by_cases here : i = site
            · simp [note, here] at hu
            · simp only [note, here, ite_false] at hu ⊢
              exact known i u hu
    | call fn args passed =>
      by_cases mem : fn ∈ quiet
      case neg => simp [checkTreeOut, mem] at h
      simp only [checkTreeOut, mem, ite_true] at h
      simp only [MeetsRW]
      refine ⟨mem, fun x m' same => ?_⟩
      refine ih _ _ _ outs (e.answer site x) _ m' _ h ok onR onW
        (fun b hb => (same b hb).trans (near b hb)) ?_
      intro i u hu
      by_cases here : i = site
      · simp [note, here] at hu
      · simp only [note, here, ite_false] at hu ⊢
        simpa only [Env.answer, here, ite_false] using known i u hu

/-- Decidable check that every `.store` in `t` targets `outPort` while every
    `.load` stays in the declared arrays of `r`. -/
def storesOnly {s : Shape} (quiet : List Int) (regs : List Nat) (outPort : Nat)
    (r : Routine s) (t : Tree) : Bool :=
  match checkCodeOut s.widths outPort (port regs) r.body
      (fun i => .arg (port regs (r.params.get i))) start [] none
      (fun _ left outs => checkTreeOut quiet t (fun _ => none) 0 {left with cells := []} outs) with
  | some [] => true
  | _ => false

theorem storesOnly_meetsRW {s : Shape} {quiet : List Int} {regs : List Nat} {outPort : Nat}
    {r : Routine s} {t : Tree} (h : storesOnly quiet regs outPort r t = true) (sp : Nat)
    (e : Env) (v : View) (m : Heap) (placed : Placed regs v e.reg) :
    MeetsRW (Declared s.widths v) (Declared (onlyPort s.widths outPort) v) quiet sp
      (fun _ _ => True) t e 0 (fun _ => 8) m := by
  unfold storesOnly at h
  split at h
  · rename_i heq
    have freshR : start.On (Declared s.widths v) e.reg m :=
      ⟨⟨trivial, rfl⟩, by simp [start], trivial, by simp [start]⟩
    have freshW : OutsOn (Declared (onlyPort s.widths outPort) v) start [] e.reg m :=
      fun _ hq => False.elim (List.not_mem_nil hq)
    obtain ⟨left, outs, _, more, go, ok', onR, onW, _, _⟩ :=
      checkCodeOut_sound s.widths outPort (port regs) v placed.base r.body _ start [] none _ []
        heq trivial freshR freshW (fun _ => rfl)
    have onR' : Path.On (Declared s.widths v) {left with cells := []} e.reg m :=
      ⟨⟨onR.good.ordered, rfl⟩, onR.tests, onR.taken, onR.places⟩
    exact checkTreeOut_meetsRW _ _ quiet sp m t (fun _ => none) 0 {left with cells := []}
      outs e (fun _ => 8) m more go ok' onR' onW (fun _ _ => rfl) (by simp)
  · cases h

/-! ### Target-abstract linked execution interface -/

structure LinkedRun (s : Shape) (outPort : Nat) (r : Routine s) where
  Ctx : Type
  Ready : Ctx → View → Prop
  Exec : Ctx → (HaleTrace.W → Prop) → (HaleTrace.W → Prop) → Heap →
    (HaleTrace.W → Heap → Prop) → Prop
  mono : ∀ {ctx R Wset m} {p q : HaleTrace.W → Heap → Prop},
    (∀ x last, p x last → q x last) →
    Exec ctx R Wset m p → Exec ctx R Wset m q
  frame : ∀ {ctx R₁ R₂ Wset m} {p : HaleTrace.W → Heap → Prop},
    (∀ a, R₁ a → R₂ a) →
    Exec ctx R₁ Wset m p →
    Exec ctx R₂ Wset m (fun x last => p x last ∧
      ∀ a, R₂ a → ¬ Wset a → last a = m a)
  congr : ∀ {ctx R Wset m₁ m₂} {p : HaleTrace.W → Heap → Prop},
    Agree R m₁ m₂ →
    Exec ctx R Wset m₂ p →
    Exec ctx R Wset m₁ (fun x last₁ => ∃ last₂, Agree R last₁ last₂ ∧ p x last₂)
  run : ∀ ctx v m, Ready ctx v →
    ∃ y after, r.run (view v) (codec v) m = some (y, after) ∧
      Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths outPort) v) m
        (fun x last => x = y ∧ Agree (Declared s.widths v) last after)

abbrev LinkedEntry := LinkedRun

/-- Sequential execution of `L` across a list of call contexts on the evolving machine heap. -/
def LinkedRun.execN {s : Shape} {outPort : Nat} {r : Routine s}
    (L : LinkedRun s outPort r) (v : View) :
    List L.Ctx → Heap → (Heap → Prop) → Prop
  | [], m, post => post m
  | ctx :: rest, m, post =>
    L.Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths outPort) v) m
      (fun _ next => L.execN v rest next post)

/-- Construct a `LinkedRun` for a native (`aarch64` or `x86_64`) entry from
    its `Carries` proof and decidable `storesOnly` write-confinement check. -/
def nativeLinkedRun {s : Shape} {quiet : List Int} {sp : Nat} {regs : List Nat}
    {outPort : Nat} {r : Routine s} {t : Tree}
    (hcarries : Carries quiet sp regs r t)
    (honly : storesOnly quiet regs outPort r t = true) :
    LinkedRun s outPort r where
  Ctx := Env
  Ready e v := Placed regs v e.reg
  Exec e R Wset m post := MeetsRW R Wset quiet sp post t e 0 (fun _ => 8) m
  mono h got := got.mono h
  frame hsub got := got.frame hsub
  congr same got := got.congr same
  run e v m placed := by
    obtain ⟨y, after, hrun, hmeets⟩ := hcarries e v m placed
    have hrw := storesOnly_meetsRW honly sp e v m placed
    exact ⟨y, after, hrun,
      (meets_and_meetsRW hmeets hrw).mono (fun _ _ h => h.1)⟩

abbrev nativeLinkedEntry {s : Shape} {quiet : List Int} {sp : Nat} {regs : List Nat}
    {outPort : Nat} {r : Routine s} {t : Tree} :=
  @nativeLinkedRun s quiet sp regs outPort r t

/-! ### Machine-heap decoding and frame helpers -/

theorem heap_load_addr {s : Shape} {v : View} {p n j : Nat}
    {last : Heap} {after : HaleMemory.Bytes}
    (fits : Fits s v) (hp : s.widths[p]? = some (some n)) (hlt : j < n)
    (same : Agree (Declared s.widths v) last (memory after)) :
    last.load (v.addr p j) 8 =
      BitVec.ofNat 64 (HaleMemory.readLE after ((v.base p).toNat + 8 * j) 8) := by
  have cov : Covers (Declared s.widths v) (v.addr p j) 8 := by
    apply declared_covers
    simp [hp, hlt]
  rw [same.load cov]
  obtain ⟨loc, size⟩ := address fits hp hlt
  unfold Heap.load
  apply congrArg (BitVec.ofNat 64)
  apply agree
  intro k hk
  have off : (BitVec.ofNat 64 k).toNat = k := Nat.mod_eq_of_lt (by omega)
  have hadd := BitVec.toNat_add_of_lt (x := v.addr p j) (y := BitVec.ofNat 64 k) (by omega)
  unfold memory
  simp only [Nat.zero_add, hadd, off, loc]

theorem heap_load_destination {s : Shape} {v : View} {a : Assignment s}
    {last : Heap} {after : HaleMemory.Bytes}
    (fits : Fits s v) (hb : a.Bounded)
    (same : Agree (Declared s.widths v) last (memory after)) :
    last.load (v.addr a.port (Assignment.subscript a.index).toNat) 8 =
      BitVec.ofNat 64 (HaleMemory.readLE after (destination a v) 8) :=
  heap_load_addr fits hb.1 hb.2.2.1 same

theorem preserved_of_agree {s : Shape} {outPort : Nat} {v : View}
    {before after : HaleMemory.Bytes} {last : Heap}
    (same : Agree (Declared s.widths v) last (memory after))
    (kept : Preserved {s with widths := s.widths.set outPort none} (view v)
      (memory before) (memory after)) :
    Preserved {s with widths := s.widths.set outPort none} (view v)
      (memory before) last := by
  intro p n hwidth j hlt k hk
  have hs : s.widths[p]? = some (some n) := by
    simp only [List.getElem?_set] at hwidth
    split at hwidth
    · simp at hwidth
    · exact hwidth
  have hcov : Covers (Declared s.widths v) (v.addr p j) 8 := by
    apply declared_covers
    simp [hs, hlt]
  have hk_lt : k.toNat < 8 := BitVec.lt_def.mp hk
  have hdecl : Declared s.widths v ((view v).addr p j + k) := by
    have hk_eq : BitVec.ofNat 64 k.toNat = k := by
      rw [BitVec.ofNat_toNat, BitVec.setWidth_eq]
    change Declared s.widths v (v.addr p j + k)
    rw [← hk_eq]
    exact hcov k.toNat hk_lt
  exact (same _ hdecl).trans (kept p n hwidth j hlt k hk)

/-! ### Single-destination quantized transfer preservation on linked code -/

/-- Linked preservation of a single-destination quantized transfer:
    every execution of `L` confines loads to `Declared s.widths v` and stores
    to `outPort = a.port`, returns the exact model word, writes the quantized
    value to the machine heap within `[lo, hi]` of `reference`, and preserves
    every input byte and untouched output byte on the machine heap. -/
def LinkedWordTransfer {s : Shape} {a : Assignment s}
    {expanded reference : Expr s.reads.length .word} {lo hi : Int}
    {r : Routine s}
    (L : LinkedRun s a.port r)
    (_exec : Source.Checked r (fun _ codec m => a.run codec m) expanded (update a))
    (_tr : LittleEndian.Transfer a expanded reference lo hi) : Prop :=
  ∀ ctx v m, Fits s v → L.Ready ctx v →
    L.Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths a.port) v) (memory m)
      (fun x last =>
        let refVal : HaleIR.Buffer.W := eval (inputs s (view v) (memory m)) reference
        let outVal : HaleIR.Buffer.W :=
          last.load (v.addr a.port (Assignment.subscript a.index).toNat) 8
        x = eval (inputs s (view v) (memory m)) expanded ∧
        Agree (Declared s.widths v) last (memory (update a v m)) ∧
        lo ≤ refVal.toInt - outVal.toInt ∧
        refVal.toInt - outVal.toInt ≤ hi ∧
        (∀ P c heap loans i, a.Placement (view v) P c heap loans i →
          Live c (v.allocation a.port).arena ∧ i = (v.allocation a.port).arena.inst ∧
          Preserved a.inputShape (view v) (memory m) last))

theorem linkedWordTransfer {s : Shape} {a : Assignment s}
    {expanded reference : Expr s.reads.length .word} {lo hi : Int}
    {r : Routine s}
    (L : LinkedRun s a.port r)
    (exec : Source.Checked r (fun _ codec m => a.run codec m) expanded (update a))
    (tr : LittleEndian.Transfer a expanded reference lo hi) :
    LinkedWordTransfer L exec tr := by
  intro ctx v m fits ready
  obtain ⟨y, after, hrun, hexec⟩ := L.run ctx v (memory m) ready
  rw [exec.bytes v m fits] at hrun
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hrun)
  refine L.mono ?_ hexec
  intro x last ⟨hx, hsame⟩
  have hout := tr.outcome v m fits
  have hload := heap_load_destination fits tr.source.1.bounds hsame
  change last.load (v.addr a.port (Assignment.subscript a.index).toNat) 8 = observed a v m at hload
  refine ⟨hx, hsame, ?_, ?_, ?_⟩
  · rw [hload]; exact hout.2.1
  · rw [hload]; exact hout.2.2.1
  · intro P c heap loans i place
    obtain ⟨l1, l2, kept⟩ := hout.2.2.2.2.1 P c heap loans i place
    exact ⟨l1, l2, preserved_of_agree hsame kept⟩

end HaleTrace.Quantized
