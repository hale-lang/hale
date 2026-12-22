import HaleCore.Claim

namespace HaleCore

/-! # Certificates and the checker

The compiler emits one certificate per certified law row; `check`
accepts or refuses it against the model, and `check_sound` is the one
theorem a generated package relies on: `check c m k = true → c.holds m`.
A generated `Proofs.lean` proves `check c m k = true` by `decide`, so the
kernel evaluates `check` on the stated rows and nothing else is trusted
about the program. -/

/-- The certificate of a claim. -/
inductive Cert where
  /-- `forbidReaches`, `forbidReachesEffects`: a set of functions
  containing every function one step from an unmasked root and closed
  under steps. The checker tests the roots and the set separately. `forbidBuilds`: a set containing
  every root and closed under construction-walk steps, every member of
  which is clean. -/
  | closure (s : List Fn)
  /-- `requireEndpoint`: the locus of the group at that end. -/
  | witness (locus : Locus)
  /-- `count`: the enumerated loci at that end. -/
  | rows (loci : List Locus)
  /-- `coverSeed`: for each topic of the seed, the locus of the group
  that subscribes it. -/
  | coverWitness (xs : List (Topic × Locus))
  /-- `bound`: the weight table, a solution of the site-count equations
  over the vertices the walk reaches. -/
  | fold (W : List (Vertex × Nat))
  /-- `causes`: the functions reachable from the root (`closure` names
  the reachability certificate); `depends`: the loci upstream of the
  locus, itself included. -/
  | loci (s : List Locus)
  /-- `forbidFlows`: the summary relation `R`; for each input `R` leaves
  out, a set of values holding the input, closed under steps and without
  the function's return; the values the sources reach upward `U`, and the
  values an argument hands into a callee and what they reach there `D`. -/
  | flows (R : List (Fn × Nat)) (C : List (Fn × Nat × List Node)) (U D : List Node)
  /-- `always`: an inductive invariant with a certificate per step and
  fact, and a certificate per fact of the claim from the invariant. -/
  | always (inv : InvCert) (impl : List FCert)
  /-- `before`: the invariant, and a certificate that it and `e₁ ≤ 0`
  give `e₂ ≤ 0`. -/
  | before (inv : InvCert) (c : FCert)
  /-- `apart`: the invariant, and a certificate per pair of steps that it
  and their guards contradict. -/
  | apart (inv : InvCert) (cs : List FCert)
  /-- `eventually`: the ranking, the invariant, and what `ProgressCert`
  holds. -/
  | eventually (c : ProgressCert)
  /-- `conserves`: the invariant, and per step of `G`, nothing (it moves
  `C` by exactly zero) or a certificate that its guard contradicts the
  invariant. -/
  | conserves (inv : InvCert) (cs : List (Option FCert))
  /-- `onlyEdges`, `coverKeys`, `noSilentLoss`, `noSilentLossGroup`,
  `requireSealed`, `requireListens`, `requireAttributed`,
  `separateDomains`: the stated rows are the certificate; the checker
  evaluates the claim on them. -/
  | none
deriving DecidableEq, Repr

/-- The functions one selected, non-avoided step from `a`. -/
def stepTargets (m : Model) (v : Via) (avoid : List Fn) (a : Fn) : List Fn :=
  (m.edges.filter (fun e => v.selects e.kind && e.src == a && !avoid.contains e.dst)).map (·.dst)

/-- `S` holds every one-step target of a root and is closed under steps. -/
def closedFrom (m : Model) (v : Via) (avoid : List Fn) (roots S : List Fn) : Bool :=
  roots.all (fun a => (stepTargets m v avoid a).all (fun b => S.contains b))
  && S.all (fun a => (stepTargets m v avoid a).all (fun b => S.contains b))

/-- The functions one construction-walk step from `a` (F.69, GH #2224):
its callees, and what evaluating its body runs. -/
def bstepTargets (m : Model) (a : Fn) : List Fn :=
  (m.edges.filter (fun e => e.kind == .calls && e.src == a)).map (·.dst)
  ++ m.runTargets (.fn a)

/-- `S` holds every root and is closed under construction-walk steps. -/
def bclosedFrom (m : Model) (roots S : List Fn) : Bool :=
  roots.all (fun a => S.contains a)
  && S.all (fun a => (bstepTargets m a).all (fun b => S.contains b))

/-- The values one step from `a` under the summary `R` (F.69, GH #2226):
its edges' targets, and a call's value when `a` is an argument whose input
a callee returns. -/
def fstepTargets (m : Model) (R : List (Fn × Nat)) (a : Node) : List Node :=
  m.fsucc a
  ++ (match m.argAt a with
    | some (s, i) =>
        if (m.calleesOf s).any (fun | .fn f => R.contains (f, i) | _ => false) then (m.resultOf s).toList else []
    | none => [])

/-- `S` is closed under steps. -/
def fcloses (m : Model) (R : List (Fn × Nat)) (S : List Node) : Bool :=
  S.all (fun a => (fstepTargets m R a).all (fun b => S.contains b))

/-- Every input is in `R`, or has a closed set of values holding it and not
the function's return. -/
def summariesOk (m : Model) (R : List (Fn × Nat)) (C : List (Fn × Nat × List Node)) : Bool :=
  m.fnodes.all (fun r => match r.input with
    | some (f, i) =>
        R.contains (f, i)
        || (match C.find? (fun c => c.1 == f && c.2.1 == i) with
          | some c => c.2.2.contains r.id && fcloses m R c.2.2
              && (match m.retOf f with
                | some x => !c.2.2.contains x
                | none => true)
          | none => false)
    | none => true)

/-- The values of every call of the function whose return `a` is. -/
def retTargets (m : Model) (a : Node) : List Node :=
  (m.fcalls.filter (fun c => match c.callee with
    | .fn f => m.retOf f == some a
    | _ => false)).filterMap (fun c => m.resultOf c.site)

/-- The callee inputs an argument or a receiver `a` is. -/
def enterTargets (m : Model) (a : Node) : List Node :=
  match m.argAt a with
  | some (s, i) => (m.calleesOf s).filterMap (fun
      | .fn f => m.inputOf f i
      | _ => none)
  | none => []

/-- F.69 (GH #2223): a difference's stated members are its base's members
less its exclusions, functions and loci alike. -/
def defOk (m : Model) (d : GroupDef) : Bool :=
  m.groupFns d.group == (m.groupFns d.base).filter (fun f => !d.exFns.contains f)
  && m.groupLoci d.group == (m.groupLoci d.base).filter (fun l => !d.exLoci.contains l)

/-- Every difference the model states holds to its definition. A package
whose model has any `groupDefs` proves `groupDefsOk model = true`; a group
row the compiler had computed wrongly would refuse here, before any claim
over it is read. -/
def groupDefsOk (m : Model) : Bool :=
  m.groupDefs.all (defOk m)

theorem defOk_sound {m : Model} {d : GroupDef} (h : defOk m d = true) :
    m.groupFns d.group = (m.groupFns d.base).filter (fun f => !d.exFns.contains f)
    ∧ m.groupLoci d.group = (m.groupLoci d.base).filter (fun l => !d.exLoci.contains l) := by
  simp only [defOk, Bool.and_eq_true, beq_iff_eq] at h
  exact h

theorem groupDefsOk_sound {m : Model} (h : groupDefsOk m = true) :
    ∀ d ∈ m.groupDefs,
      m.groupFns d.group = (m.groupFns d.base).filter (fun f => !d.exFns.contains f)
      ∧ m.groupLoci d.group = (m.groupLoci d.base).filter (fun l => !d.exLoci.contains l) := by
  intro d hd
  simp only [groupDefsOk, List.all_eq_true] at h
  exact defOk_sound (h d hd)

/-- The checker. -/
def check (c : Claim) (m : Model) (k : Cert) : Bool :=
  match c, k with
  | .forbidReaches s d v av during, .closure S =>
      let roots := m.reachRoots s during av
      closedFrom m v av roots S
      && (m.groupFns d).all (fun b => !roots.contains b && !S.contains b)
  | .forbidReachesEffects s atoms v av during, .closure S =>
      let roots := m.reachRoots s during av
      closedFrom m v av roots S
      && (roots ++ S).all (fun b => !m.carriesAny b atoms)
  | .onlyEdges s d grants, .none =>
      m.edges.all (fun e =>
        !((m.groupFns s).contains e.src && (m.groupFns d).contains e.dst)
        || grants.contains ⟨e.kind, e.topic⟩)
  | .requireEndpoint p g t, .witness l =>
      (m.groupLoci g).contains l && (m.endpointLoci p t).contains l
  | .count p t c n, .rows loci =>
      (loci == m.endpointLoci p t) && c.decide loci.length n
  | .coverKeys t lo hi g, .none =>
      (keysIn lo hi).all (fun k => (m.recipients t g k).length == 1)
  | .noSilentLoss t, .none =>
      m.routes.any (fun r => r.topic == t && r.lossless)
  | .noSilentLossGroup g, .none =>
      !(m.routesOf g).isEmpty && (m.routesOf g).all (fun t => m.routes.any (fun r => r.topic == t && r.lossless))
  | .requireSealed g, .none =>
      (m.groupLoci g).all (fun l => m.sealed.contains l)
  | .requireListens g cls, .none =>
      (m.listensOf g).all (fun r => cls.admits r)
  | .forbidBuilds g ty fields, .closure S =>
      (m.groupLoci g).all (fun l => m.cleanOwner (.locus l) ty fields
          && (m.builtFrom (.locus l)).all (fun lb => m.cleanBuilt lb ty fields))
      && bclosedFrom m (m.buildRoots g) S
      && S.all (fun b => m.cleanOwner (.fn b) ty fields
          && (m.builtFrom (.fn b)).all (fun lb => m.cleanBuilt lb ty fields))
  | .forbidFlows ty field sinks mods, .flows R C U D =>
      summariesOk m R C
      && m.fnodes.all (fun r => !r.source m ty field sinks mods || U.contains r.id)
      && U.all (fun a => (fstepTargets m R a ++ retTargets m a).all (fun b => U.contains b))
      && (U ++ D).all (fun a => (enterTargets m a).all (fun b => D.contains b))
      && fcloses m R D
      && m.fnodes.all (fun r => !(U.contains r.id || D.contains r.id) || !r.bad m sinks mods)
  | .requireAttributed c, .none =>
      m.attribution.all (fun r => !r.classes.contains c || m.userClassed.contains r.fn)
  | .separateDomains a b, .none =>
      (m.placedOf a).all (fun p => (m.placedOf b).all (fun q => p.domain != q.domain))
  | .coverSeed s g, .coverWitness xs =>
      (m.seedTopicsOf s).all (fun t => match xs.find? (fun x => x.1 == t) with
        | some x => (m.groupLoci g).contains x.2 && (m.endpointLoci false t).contains x.2
        | Option.none => false)
  | .bound g atoms limit, .fold W =>
      foldOk m atoms (m.groupFns g) W && (m.groupFns g).all (fun r => wOf W r ≤ limit)
  | .causes root allowed, .closure S =>
      closedFrom m ⟨true, true⟩ [] [root] S
      && m.edges.all (fun e =>
        !(e.kind == .bus && (e.src == root || S.contains e.src))
        || (m.effectsOf e.dst).all (fun a => allowed.contains a))
  | .depends l declared, .loci S =>
      S.contains l
      && S.all (fun a => (m.upstreamOf a).all (fun b => S.contains b))
      && S.all (fun a => (m.subjectsOf a).all (fun x => declared.contains x))
  | .always P, .always inv impl => checkAlways m.sys P inv impl
  | .before e₁ e₂, .before inv c => checkBefore m.sys e₁ e₂ inv c
  | .apart as bs, .apart inv cs => checkApart m.sys as bs inv cs
  | .eventually P G born, .eventually c => checkEventually m.sys P G born c
  | .conserves C G, .conserves inv cs => checkConserves m.sys C G inv cs
  | _, _ => false

/-! ## Soundness -/

theorem mem_stepTargets {m : Model} {v : Via} {avoid : List Fn} {a b : Fn} :
    b ∈ stepTargets m v avoid a ↔ Step m v avoid a b := by
  simp [stepTargets, Step]
  grind

/-- A set closed under steps holds everything reachable from its members. -/
theorem reach_in_closure {m : Model} {v : Via} {avoid : List Fn} {S : List Fn}
    (closed : ∀ a ∈ S, ∀ b, Step m v avoid a b → b ∈ S) :
    ∀ {c b : Fn}, Reach m v avoid c b → c ∈ S → b ∈ S := by
  intro c b h
  induction h with
  | refl => exact id
  | step _ hstep ih => intro hc; exact closed _ (ih hc) _ hstep

/-- Whatever a root reaches by one or more steps is in a closed set. -/
theorem closedFrom_sound {m : Model} {v : Via} {avoid : List Fn} {roots S : List Fn}
    (h : closedFrom m v avoid roots S = true) :
    ∀ a ∈ roots, ∀ b, ReachPos m v avoid a b → b ∈ S := by
  simp only [closedFrom, Bool.and_eq_true, List.all_eq_true] at h
  obtain ⟨hroots, hclosed⟩ := h
  have closed : ∀ a ∈ S, ∀ b, Step m v avoid a b → b ∈ S := by
    intro a ha b hb
    have := hclosed a ha b (mem_stepTargets.mpr hb)
    simpa using this
  intro a ha b ⟨c, hac, hcb⟩
  have hc : c ∈ S := by simpa using hroots a ha c (mem_stepTargets.mpr hac)
  exact reach_in_closure closed hcb hc

theorem mem_bstepTargets {m : Model} {a b : Fn} :
    b ∈ bstepTargets m a ↔ BStep m a b := by
  simp [bstepTargets, BStep]
  grind

/-- A set closed under construction-walk steps holds everything the walk
reaches from its members. -/
theorem breach_in_closure {m : Model} {S : List Fn}
    (closed : ∀ a ∈ S, ∀ b, BStep m a b → b ∈ S) :
    ∀ {c b : Fn}, BReach m c b → c ∈ S → b ∈ S := by
  intro c b h
  induction h with
  | refl => exact id
  | step _ hstep ih => intro hc; exact closed _ (ih hc) _ hstep

/-- Whatever a root reaches along the construction walk is in a set that
holds the roots and is closed under its steps. -/
theorem bclosedFrom_sound {m : Model} {roots S : List Fn}
    (h : bclosedFrom m roots S = true) :
    ∀ a ∈ roots, ∀ b, BReach m a b → b ∈ S := by
  simp only [bclosedFrom, Bool.and_eq_true, List.all_eq_true] at h
  obtain ⟨hroots, hclosed⟩ := h
  have closed : ∀ a ∈ S, ∀ b, BStep m a b → b ∈ S := by
    intro a ha b hb
    have := hclosed a ha b (mem_bstepTargets.mpr hb)
    simpa using this
  intro a ha b hr
  exact breach_in_closure closed hr (by simpa using hroots a ha)

theorem Cmp.decide_sound {c : Cmp} {a b : Nat} (h : c.decide a b = true) : c.holds a b := by
  cases c <;> simp [Cmp.decide, Cmp.holds] at h ⊢ <;> omega

/-- Zero or more steps is no step, or one or more. -/
theorem reach_cases {m : Model} {v : Via} {avoid : List Fn} {a b : Fn}
    (h : Reach m v avoid a b) : a = b ∨ ReachPos m v avoid a b := by
  induction h with
  | refl => exact Or.inl rfl
  | step hab hbc ih =>
    cases ih with
    | inl heq => subst heq; exact Or.inr ⟨_, hbc, Reach.refl _⟩
    | inr hpos =>
      obtain ⟨d, had, hdb⟩ := hpos
      exact Or.inr ⟨d, had, Reach.step hdb hbc⟩

/-- The certificate covers positive paths. The roots cover zero steps. -/
theorem closedFrom_reach {m : Model} {v : Via} {avoid roots S : List Fn} {a b : Fn}
    (h : closedFrom m v avoid roots S = true) (ha : a ∈ roots)
    (hr : Reach m v avoid a b) : b ∈ roots ++ S := by
  rcases reach_cases hr with rfl | hp
  · exact List.mem_append_left _ ha
  · exact List.mem_append_right _ (closedFrom_sound h a ha b hp)

/-- A set of loci closed under upstream steps holds everything upstream of its members. -/
theorem up_in_closure {m : Model} {S : List Locus}
    (closed : ∀ a ∈ S, ∀ b, (⟨a, b⟩ : Upstream) ∈ m.upstream → b ∈ S) :
    ∀ {l l' : Locus}, Up m l l' → l ∈ S → l' ∈ S := by
  intro l l' h
  induction h with
  | refl => exact id
  | step _ hstep ih => intro hl; exact closed _ (ih hl) _ hstep

theorem mem_calleesOf {m : Model} {s : Site} {c : FCallee} (h : c ∈ m.calleesOf s) :
    ∃ x ∈ m.fcalls, x.site = s ∧ x.callee = c := by
  simp only [Model.calleesOf, List.mem_map, List.mem_filter, beq_iff_eq] at h
  obtain ⟨x, ⟨hx, hs⟩, hc⟩ := h
  exact ⟨x, hx, hs, hc⟩

theorem mem_fstepTargets {m : Model} {R : List (Fn × Nat)} {a b : Node}
    (h : FStep m R a b) : b ∈ fstepTargets m R a := by
  unfold fstepTargets
  rcases h with he | ⟨s, i, f, harg, hf, hR, hres⟩
  · apply List.mem_append_left
    simp only [Model.fsucc, List.mem_map, List.mem_filter, beq_iff_eq]
    exact ⟨(a, b), ⟨he, rfl⟩, rfl⟩
  · apply List.mem_append_right
    rw [harg]
    have hany : (m.calleesOf s).any (fun | .fn f => R.contains (f, i) | _ => false) = true := by
      rw [List.any_eq_true]
      exact ⟨.fn f, hf, by simpa using hR⟩
    show b ∈ (if (m.calleesOf s).any (fun | .fn f => R.contains (f, i) | _ => false) then (m.resultOf s).toList else [])
    rw [ite_eq_left hany, hres]
    simp

/-- A set closed under steps holds whatever its members reach. -/
theorem sreach_in_closure {m : Model} {R : List (Fn × Nat)} {S : List Node}
    (h : fcloses m R S = true) : ∀ {a b : Node}, SReach m R a b → a ∈ S → b ∈ S := by
  simp only [fcloses, List.all_eq_true] at h
  intro a b hr
  induction hr with
  | refl => exact id
  | step _ hstep ih =>
    intro ha
    have := h _ (ih ha) _ (mem_fstepTargets hstep)
    simpa using this

theorem fstep_in_closure {m : Model} {R : List (Fn × Nat)} {S : List Node}
    (h : fcloses m R S = true) {a b : Node} (hab : FStep m R a b) (ha : a ∈ S) : b ∈ S := by
  simp only [fcloses, List.all_eq_true] at h
  have := h a ha b (mem_fstepTargets hab)
  simpa using this

theorem summariesOk_sound {m : Model} {R : List (Fn × Nat)} {C : List (Fn × Nat × List Node)}
    (h : summariesOk m R C = true) : Summarizes m R := by
  intro f i n r hin hret hreach
  simp only [Model.inputOf, Option.map_eq_some_iff] at hin
  obtain ⟨row, hfind, hid⟩ := hin
  have hmem := List.mem_of_find?_eq_some hfind
  have hinput : row.input = some (f, i) := by simpa using List.find?_some hfind
  simp only [summariesOk, List.all_eq_true] at h
  have hh := h row hmem
  rw [hinput] at hh
  simp only [Bool.or_eq_true] at hh
  rcases hh with hR | hC
  · simpa using hR
  · cases hc : C.find? (fun c => c.1 == f && c.2.1 == i) with
    | none => simp [hc] at hC
    | some c =>
      rw [hc] at hC
      simp only [Bool.and_eq_true] at hC
      obtain ⟨⟨hn, hclosed⟩, hnot⟩ := hC
      rw [hret] at hnot
      have hnS : n ∈ c.2.2 := by rw [← hid]; simpa using hn
      have hrS := sreach_in_closure hclosed hreach hnS
      simp [hrS] at hnot

theorem fup_in {m : Model} {R : List (Fn × Nat)} {src : Node → Prop} {U : List Node}
    (hsrc : ∀ n, src n → n ∈ U)
    (hclosed : ∀ a ∈ U, ∀ b ∈ fstepTargets m R a ++ retTargets m a, b ∈ U) :
    ∀ {n : Node}, FUp m R src n → n ∈ U := by
  intro n h
  induction h with
  | source hs => exact hsrc _ hs
  | step _ hstep ih => exact hclosed _ ih _ (List.mem_append_left _ (mem_fstepTargets hstep))
  | @ret a b f s _ hret hf hres ih =>
    apply hclosed _ ih
    apply List.mem_append_right
    obtain ⟨x, hx, hxs, hxc⟩ := mem_calleesOf hf
    simp only [retTargets, List.mem_filterMap, List.mem_filter]
    refine ⟨x, ⟨hx, ?_⟩, ?_⟩
    · rw [hxc]; simp [hret]
    · rw [hxs]; exact hres

theorem fdown_in {m : Model} {R : List (Fn × Nat)} {src : Node → Prop} {U D : List Node}
    (hup : ∀ {n : Node}, FUp m R src n → n ∈ U)
    (henter : ∀ a ∈ U ++ D, ∀ b ∈ enterTargets m a, b ∈ D)
    (hclosed : fcloses m R D = true) :
    ∀ {n : Node}, FDown m R src n → n ∈ D := by
  have enter : ∀ {a b : Node} {s : Site} {i : Nat} {f : Fn}, a ∈ U ++ D → m.argAt a = some (s, i) →
      FCallee.fn f ∈ m.calleesOf s → m.inputOf f i = some b → b ∈ D := by
    intro a b s i f ha harg hf hin
    apply henter a ha
    simp only [enterTargets, harg, List.mem_filterMap]
    exact ⟨.fn f, hf, hin⟩
  intro n h
  induction h with
  | enterUp hu harg hf hin => exact enter (List.mem_append_left _ (hup hu)) harg hf hin
  | enterDown _ harg hf hin ih => exact enter (List.mem_append_right _ ih) harg hf hin
  | step _ hstep ih => exact fstep_in_closure hclosed hstep ih

/-- The theorem a generated package stands on. -/
theorem check_sound (c : Claim) (m : Model) (k : Cert) (h : check c m k = true) : c.holds m := by
  cases c with
  | forbidReaches s d v av during =>
    cases k with
    | closure S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨hclosed, hdst⟩ := h
      intro a ha b hb hreach
      have missed : b ∉ m.reachRoots s during av ++ S := by simpa using hdst b hb
      exact missed (closedFrom_reach hclosed ha hreach)
    | _ => simp [check] at h
  | forbidReachesEffects s atoms v av during =>
    cases k with
    | closure S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      intro a ha b hb hreach
      have quiet := h.2 b (closedFrom_reach h.1 ha hreach)
      simp [hb] at quiet
    | _ => simp [check] at h
  | onlyEdges s d grants =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true] at h
      intro e he hs hd
      have hh := h e he
      simp at hh
      grind
    | _ => simp [check] at h
  | requireEndpoint p g t =>
    cases k with
    | witness l =>
      simp only [check, Bool.and_eq_true] at h
      exact ⟨l, by simpa using h.1, by simpa using h.2⟩
    | _ => simp [check] at h
  | count p t c n =>
    cases k with
    | rows loci =>
      simp only [check, Bool.and_eq_true, beq_iff_eq] at h
      obtain ⟨hl, hc⟩ := h
      subst hl
      exact Cmp.decide_sound hc
    | _ => simp [check] at h
  | coverKeys t lo hi g =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true, beq_iff_eq] at h
      intro key hk
      exact h key hk
    | _ => simp [check] at h
  | noSilentLoss t =>
    cases k with
    | none =>
      simp only [check, List.any_eq_true, Bool.and_eq_true, beq_iff_eq] at h
      obtain ⟨r, hr, ht, hl⟩ := h
      exact ⟨r, hr, ht, hl⟩
    | _ => simp [check] at h
  | noSilentLossGroup g =>
    cases k with
    | none =>
      simp only [check, Bool.and_eq_true, List.all_eq_true, List.any_eq_true, beq_iff_eq] at h
      obtain ⟨hne, hall⟩ := h
      refine ⟨?_, ?_⟩
      · intro hempty
        simp [hempty] at hne
      · intro t ht
        obtain ⟨r, hr, hrt, hl⟩ := hall t ht
        exact ⟨r, hr, hrt, hl⟩
    | _ => simp [check] at h
  | requireSealed g =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true] at h
      intro l hl
      simpa using h l hl
    | _ => simp [check] at h
  | requireListens g cls =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true] at h
      intro r hr
      exact h r hr
    | _ => simp [check] at h
  | forbidBuilds g ty fields =>
    cases k with
    | closure S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨⟨hloci, hclosed⟩, hclean⟩ := h
      refine ⟨hloci, ?_⟩
      intro a ha b hr
      have hb : b ∈ S := bclosedFrom_sound hclosed a ha b hr
      have hh := hclean b hb
      exact hh
    | _ => simp [check] at h
  | forbidFlows ty field sinks mods =>
    cases k with
    | flows R C U D =>
      simp only [check, Bool.and_eq_true] at h
      obtain ⟨⟨⟨⟨⟨hsum, hsrc⟩, hup⟩, henter⟩, hdown⟩, hclean⟩ := h
      refine ⟨R, summariesOk_sound hsum, ?_⟩
      simp only [List.all_eq_true] at hsrc hup henter hclean
      have hsrc' : ∀ n, m.flowSource ty field sinks mods n → n ∈ U := by
        intro n ⟨r, hr, hid, hs⟩
        have := hsrc r hr
        rw [hs] at this
        rw [← hid]; simpa using this
      have hup' : ∀ a ∈ U, ∀ b ∈ fstepTargets m R a ++ retTargets m a, b ∈ U := by
        intro a ha b hb
        simpa using hup a ha b hb
      have henter' : ∀ a ∈ U ++ D, ∀ b ∈ enterTargets m a, b ∈ D := by
        intro a ha b hb
        simpa using henter a ha b hb
      have hU := fun {n} (hn : FUp m R (m.flowSource ty field sinks mods) n) => fup_in hsrc' hup' hn
      intro r hr htaint
      have hin : r.id ∈ U ∨ r.id ∈ D := by
        rcases htaint with hu | hd
        · exact Or.inl (hU hu)
        · exact Or.inr (fdown_in hU henter' hdown hd)
      have hh := hclean r hr
      rcases hin with hu | hd <;> simp_all
    | _ => simp [check] at h
  | requireAttributed c =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true] at h
      intro r hr hc
      have hh := h r hr
      simp [hc] at hh
      exact hh
    | _ => simp [check] at h
  | separateDomains a b =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true] at h
      intro p hp q hq
      have hh := h p hp q hq
      simpa using hh
    | _ => simp [check] at h
  | coverSeed s g =>
    cases k with
    | coverWitness xs =>
      simp only [check, List.all_eq_true] at h
      intro t ht
      have hh := h t ht
      cases hfind : xs.find? (fun x => x.1 == t) with
      | none => simp [hfind] at hh
      | some x =>
        simp only [hfind, Bool.and_eq_true] at hh
        exact ⟨x.2, by simpa using hh.1, by simpa using hh.2⟩
    | _ => simp [check] at h
  | bound g atoms limit =>
    cases k with
    | fold W =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨hfold, hroots⟩ := h
      refine ⟨W, hfold, ?_⟩
      intro r hr
      have := hroots r hr
      simpa using this
    | _ => simp [check] at h
  | causes root allowed =>
    cases k with
    | closure S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨hclosed, hedges⟩ := h
      intro hd ⟨p, hreach, e, he, hkind, hsrc, hdst⟩ a ha
      have hp : p = root ∨ p ∈ S := by
        cases reach_cases hreach with
        | inl heq => exact Or.inl heq.symm
        | inr hpos => exact Or.inr (closedFrom_sound hclosed root (by simp) p hpos)
      have hh := hedges e he
      subst hsrc hdst
      cases hp with
      | inl heq => subst heq; simp [hkind] at hh; exact hh a ha
      | inr hS => simp [hkind, hS] at hh; exact hh a ha
    | _ => simp [check] at h
  | depends l declared =>
    cases k with
    | loci S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨⟨hl, hclosed⟩, hsubj⟩ := h
      have closed : ∀ a ∈ S, ∀ b, (⟨a, b⟩ : Upstream) ∈ m.upstream → b ∈ S := by
        intro a ha b hb
        have hmem : b ∈ m.upstreamOf a := by
          simp only [Model.upstreamOf, List.mem_map, List.mem_filter]
          exact ⟨⟨a, b⟩, ⟨hb, by simp⟩, rfl⟩
        have := hclosed a ha b hmem
        simpa using this
      intro l' hup x hx
      have hl' : l' ∈ S := up_in_closure closed hup (by simpa using hl)
      have := hsubj l' hl' x hx
      simpa using this
    | _ => simp [check] at h
  | always P =>
    cases k with
    | always inv impl => exact checkAlways_sound m.sys P inv impl h
    | _ => simp [check] at h
  | before e₁ e₂ =>
    cases k with
    | before inv c => exact checkBefore_sound m.sys e₁ e₂ inv c h
    | _ => simp [check] at h
  | apart as bs =>
    cases k with
    | apart inv cs => exact checkApart_sound m.sys as bs inv cs h
    | _ => simp [check] at h
  | eventually P G born =>
    cases k with
    | eventually c => exact checkEventually_sound m.sys P G born c h
    | _ => simp [check] at h
  | conserves C G =>
    cases k with
    | conserves inv cs => exact checkConserves_sound m.sys C G inv cs h
    | _ => simp [check] at h

end HaleCore
