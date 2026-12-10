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
  containing every function one step from a root and closed under
  steps, disjoint from the destination. `forbidBuilds`: a set containing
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
      closedFrom m v av (m.roots s during) S
      && (m.groupFns d).all (fun b => !S.contains b)
  | .forbidReachesEffects s atoms v av during, .closure S =>
      closedFrom m v av (m.roots s during) S
      && S.all (fun b => !m.carriesAny b atoms)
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

/-- A set of loci closed under upstream steps holds everything upstream of its members. -/
theorem up_in_closure {m : Model} {S : List Locus}
    (closed : ∀ a ∈ S, ∀ b, (⟨a, b⟩ : Upstream) ∈ m.upstream → b ∈ S) :
    ∀ {l l' : Locus}, Up m l l' → l ∈ S → l' ∈ S := by
  intro l l' h
  induction h with
  | refl => exact id
  | step _ hstep ih => intro hl; exact closed _ (ih hl) _ hstep

/-- The theorem a generated package stands on. -/
theorem check_sound (c : Claim) (m : Model) (k : Cert) (h : check c m k = true) : c.holds m := by
  cases c with
  | forbidReaches s d v av during =>
    cases k with
    | closure S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨hclosed, hdst⟩ := h
      intro a ha b hb hreach
      have hbS : b ∈ S := closedFrom_sound hclosed a ha b hreach
      have hbn : b ∉ S := by simpa using hdst b hb
      exact hbn hbS
    | _ => simp [check] at h
  | forbidReachesEffects s atoms v av during =>
    cases k with
    | closure S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨hclosed, hcarry⟩ := h
      intro a ha b hb hreach
      have hbS : b ∈ S := closedFrom_sound hclosed a ha b hreach
      have := hcarry b hbS
      simp [hb] at this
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

end HaleCore
