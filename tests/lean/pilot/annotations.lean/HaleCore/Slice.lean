import HaleCore.Check

namespace HaleCore

/-! # Slices

A generated package proves each theorem over a slice of the model: the
rows its claim can look at. For a reachability claim the slice keeps
every edge whose source is a root or reachable from one; for an
`only edges` claim every edge whose source is in the source group; for
`bound` every walked vertex the weight table names; for `causes` the
edges from the root's reach; for `depends` the upstream rows of the loci
the closure names. Everything else of the model is stated unchanged.

The lemmas here are proved once: a claim that holds on such a slice
holds on the whole. The compiler emits the slice and states, in the
package's manifest, the rule it kept rows by; that the slice is faithful
to the whole model is part of the projection, which the trusted base
names (spec/verification.md § Claims as theorems). -/

/-- `s` is `m` with the edges cut to those whose source `keep` selects. -/
structure EdgeSlice (s m : Model) (keep : Fn → Prop) : Prop where
  sub : ∀ e ∈ s.edges, e ∈ m.edges
  kept : ∀ e ∈ m.edges, keep e.src → e ∈ s.edges
  groups : s.groups = m.groups
  phaseOf : s.phaseOf = m.phaseOf
  directEffects : s.directEffects = m.directEffects
  effects : s.effects = m.effects

theorem EdgeSlice.groupFns {s m : Model} {keep} (h : EdgeSlice s m keep) (g : Group) :
    s.groupFns g = m.groupFns g := by
  simp [Model.groupFns, h.groups]

theorem EdgeSlice.roots {s m : Model} {keep} (h : EdgeSlice s m keep) (g : Group) (d : Option Phase) :
    s.roots g d = m.roots g d := by
  cases d <;> simp [Model.roots, Model.inPhase, h.groupFns, h.phaseOf]

theorem EdgeSlice.carriesAny {s m : Model} {keep} (h : EdgeSlice s m keep) (f : Fn) (atoms : List Atom) :
    s.carriesAny f atoms = m.carriesAny f atoms := by
  simp [Model.carriesAny, h.directEffects]

theorem EdgeSlice.effectsOf {s m : Model} {keep} (h : EdgeSlice s m keep) (f : Fn) :
    s.effectsOf f = m.effectsOf f := by
  simp [Model.effectsOf, h.effects]

/-- A step of the whole model from a kept source is a step of the slice. -/
theorem EdgeSlice.step {s m : Model} {keep} (h : EdgeSlice s m keep) {v : Via} {avoid : List Fn}
    {a b : Fn} (ha : keep a) (hs : Step m v avoid a b) : Step s v avoid a b := by
  obtain ⟨e, he, hsel, hsrc, hdst, hav⟩ := hs
  exact ⟨e, h.kept e he (hsrc ▸ ha), hsel, hsrc, hdst, hav⟩

/-- Whatever the whole model reaches from a kept vertex, along a set
`keep` closed under its steps, the slice reaches. -/
theorem EdgeSlice.reach {s m : Model} {keep} (h : EdgeSlice s m keep) {v : Via} {avoid : List Fn}
    (closed : ∀ a b, keep a → Step m v avoid a b → keep b) :
    ∀ {a b : Fn}, Reach m v avoid a b → keep a → Reach s v avoid a b ∧ keep b := by
  intro a b hr
  induction hr with
  | refl => intro ha; exact ⟨Reach.refl _, ha⟩
  | step _ hstep ih =>
    intro ha
    obtain ⟨hr', hb⟩ := ih ha
    exact ⟨Reach.step hr' (h.step hb hstep), closed _ _ hb hstep⟩

theorem EdgeSlice.reachPos {s m : Model} {keep} (h : EdgeSlice s m keep) {v : Via} {avoid : List Fn}
    (closed : ∀ a b, keep a → Step m v avoid a b → keep b) {a b : Fn}
    (ha : keep a) (hr : ReachPos m v avoid a b) : ReachPos s v avoid a b := by
  obtain ⟨c, hac, hcb⟩ := hr
  have hc : keep c := closed _ _ ha hac
  exact ⟨c, h.step ha hac, (h.reach closed hcb hc).1⟩

/-- `forbid reaches(SRC, DST)` on a slice that keeps the roots' reach holds on the whole. -/
theorem holds_of_slice_forbidReaches {s m : Model} {keep} (h : EdgeSlice s m keep)
    {src dst : Group} {v : Via} {avoid : List Fn} {during : Option Phase}
    (hroots : ∀ a ∈ m.roots src during, keep a)
    (closed : ∀ a b, keep a → Step m v avoid a b → keep b)
    (hs : Claim.holds s (.forbidReaches src dst v avoid during)) :
    Claim.holds m (.forbidReaches src dst v avoid during) := by
  intro a ha b hb hr
  have ha' : a ∈ s.roots src during := by rw [h.roots]; exact ha
  have hb' : b ∈ s.groupFns dst := by rw [h.groupFns]; exact hb
  exact hs a ha' b hb' (h.reachPos closed (hroots a ha) hr)

/-- `forbid reaches(SRC, effects(C))` on such a slice holds on the whole. -/
theorem holds_of_slice_forbidReachesEffects {s m : Model} {keep} (h : EdgeSlice s m keep)
    {src : Group} {atoms : List Atom} {v : Via} {avoid : List Fn} {during : Option Phase}
    (hroots : ∀ a ∈ m.roots src during, keep a)
    (closed : ∀ a b, keep a → Step m v avoid a b → keep b)
    (hs : Claim.holds s (.forbidReachesEffects src atoms v avoid during)) :
    Claim.holds m (.forbidReachesEffects src atoms v avoid during) := by
  refine ⟨fun a ha hav => ?_, fun a ha b hb hr => ?_⟩
  · rw [← h.carriesAny]
    exact hs.1 a (by rw [h.roots]; exact ha) hav
  · have ha' : a ∈ s.roots src during := by rw [h.roots]; exact ha
    have hb' : s.carriesAny b atoms = true := by rw [h.carriesAny]; exact hb
    exact hs.2 a ha' b hb' (h.reachPos closed (hroots a ha) hr)

/-- `only edges` on a slice that keeps every edge from the source group holds on the whole. -/
theorem holds_of_slice_onlyEdges {s m : Model} {keep} (h : EdgeSlice s m keep)
    {src dst : Group} {grants : List Grant}
    (hsrc : ∀ a ∈ m.groupFns src, keep a)
    (hs : Claim.holds s (.onlyEdges src dst grants)) :
    Claim.holds m (.onlyEdges src dst grants) := by
  intro e he hes hed
  have he' : e ∈ s.edges := h.kept e he (hsrc _ hes)
  have hes' : e.src ∈ s.groupFns src := by rw [h.groupFns]; exact hes
  have hed' : e.dst ∈ s.groupFns dst := by rw [h.groupFns]; exact hed
  exact hs e he' hes' hed'

/-- `causes` on a slice that keeps the root's reach holds on the whole. -/
theorem holds_of_slice_causes {s m : Model} {keep} (h : EdgeSlice s m keep)
    {root : Fn} {allowed : List Atom}
    (hroot : keep root)
    (closed : ∀ a b, keep a → Step m ⟨true, true⟩ [] a b → keep b)
    (hs : Claim.holds s (.causes root allowed)) :
    Claim.holds m (.causes root allowed) := by
  intro hd ⟨p, hr, e, he, hk, hsrc, hdst⟩ a ha
  obtain ⟨hr', hp⟩ := h.reach closed hr hroot
  have he' : e ∈ s.edges := h.kept e he (hsrc ▸ hp)
  have ha' : a ∈ s.effectsOf hd := by rw [h.effectsOf]; exact ha
  exact hs hd ⟨p, hr', e, he', hk, hsrc, hdst⟩ a ha'

/-- `s` is `m` with the walked graph cut to the vertices `keep` selects. -/
structure WalkSlice (s m : Model) (keep : Vertex → Prop) : Prop where
  sub : ∀ row ∈ s.walk, row ∈ m.walk
  kept : ∀ row ∈ m.walk, keep row.v → row ∈ s.walk
  groups : s.groups = m.groups

theorem WalkSlice.groupFns {s m : Model} {keep} (h : WalkSlice s m keep) (g : Group) :
    s.groupFns g = m.groupFns g := by
  simp [Model.groupFns, h.groups]

/-- A solution over a slice that keeps every vertex the table names is a solution over the whole. -/
theorem WalkSlice.foldOk {s m : Model} {keep} (h : WalkSlice s m keep)
    {atoms : List Atom} {roots : List Fn} {W : List (Vertex × Nat)}
    (hkeep : ∀ p ∈ W, keep p.1)
    (hf : foldOk s atoms roots W = true) : foldOk m atoms roots W = true := by
  simp only [HaleCore.foldOk, Bool.and_eq_true, List.all_eq_true] at hf ⊢
  obtain ⟨hroots, hrows⟩ := hf
  refine ⟨hroots, ?_⟩
  intro p hp
  obtain ⟨hany, hall⟩ := hrows p hp
  constructor
  · simp only [List.any_eq_true] at hany ⊢
    obtain ⟨row, hrow, hv⟩ := hany
    exact ⟨row, h.sub row hrow, hv⟩
  · intro row hrow
    have hv : row.v = p.1 := by simpa using (List.mem_filter.mp hrow).2
    have hrow' : row ∈ s.walk.filter (fun row => row.v == p.1) :=
      List.mem_filter.mpr ⟨h.kept row (List.mem_filter.mp hrow).1 (hv ▸ hkeep p hp), by simp [hv]⟩
    exact hall row hrow'

/-- `bound` on a slice that keeps the table's vertices holds on the whole. -/
theorem holds_of_slice_bound {s m : Model} {keep} (h : WalkSlice s m keep)
    {g : Group} {atoms : List Atom} {limit : Nat} {W : List (Vertex × Nat)}
    (hkeep : ∀ p ∈ W, keep p.1)
    (hs : foldOk s atoms (s.groupFns g) W = true ∧ ∀ r ∈ s.groupFns g, wOf W r ≤ limit) :
    Claim.holds m (.bound g atoms limit) := by
  refine ⟨W, ?_, ?_⟩
  · have := h.foldOk hkeep hs.1
    rwa [h.groupFns] at this
  · intro r hr
    exact hs.2 r (by rw [h.groupFns]; exact hr)

/-- `s` is `m` with the upstream rows cut to the loci `keep` selects. -/
structure UpSlice (s m : Model) (keep : Locus → Prop) : Prop where
  sub : ∀ u ∈ s.upstream, u ∈ m.upstream
  kept : ∀ u ∈ m.upstream, keep u.locus → u ∈ s.upstream
  locusSubjects : s.locusSubjects = m.locusSubjects

theorem UpSlice.up {s m : Model} {keep} (h : UpSlice s m keep)
    (closed : ∀ a b, keep a → (⟨a, b⟩ : Upstream) ∈ m.upstream → keep b) :
    ∀ {a b : Locus}, Up m a b → keep a → Up s a b ∧ keep b := by
  intro a b hu
  induction hu with
  | refl => intro ha; exact ⟨Up.refl _, ha⟩
  | step _ hstep ih =>
    intro ha
    obtain ⟨hu', hb⟩ := ih ha
    exact ⟨Up.step hu' (h.kept _ hstep hb), closed _ _ hb hstep⟩

/-- `depends` on a slice that keeps the locus's upstream holds on the whole. -/
theorem holds_of_slice_depends {s m : Model} {keep} (h : UpSlice s m keep)
    {l : Locus} {declared : List Subject}
    (hl : keep l)
    (closed : ∀ a b, keep a → (⟨a, b⟩ : Upstream) ∈ m.upstream → keep b)
    (hs : Claim.holds s (.depends l declared)) :
    Claim.holds m (.depends l declared) := by
  intro l' hup x hx
  have hx' : x ∈ s.subjectsOf l' := by simp [Model.subjectsOf, h.locusSubjects]; simpa [Model.subjectsOf] using hx
  exact hs l' (h.up closed hup hl).1 x hx'

end HaleCore
