import HaleCore

/-! An additive extension to HaleCore 0.54.0, package schema 13.
    These proofs concern the model. They say nothing about how an operation
    gets classified, or whether a native runtime performs it. -/
namespace HaleCore

/-- A frame is in scope at zero distance (unless avoided) or on a positive
    call/delivery chain. The latter uses the existing Carries semantics. -/
def InScope (v : Via) (av : List Fn) (a : Fn) (fr : Frame) : Prop :=
  (fr.fn = a ∧ av.contains a = false) ∨ Carries v av a fr

theorem effects_runs {P : Prog} {m : Model} (hd : derivationOk P.lower m = true)
    {s : Group} {atoms : List Atom} {v : Via} {av : List Fn} {d : Option Phase}
    (hc : (Claim.forbidReachesEffects s atoms v av d).holds m)
    {c : Config} (he : Exec P c) :
    ∀ fr ∈ c.running, ∀ a ∈ m.roots s d, InScope v av a fr →
      m.carriesAny fr.fn atoms = false := by
  intro fr hf a ha hs
  rcases hs with ⟨h, hna⟩ | h
  · rw [h]
    exact hc.1 a ha hna
  · have path := carries_reach hd (derivationOk_wf hd) ((exec_wf he).1 fr hf) h
    cases hx : m.carriesAny fr.fn atoms with
    | false => rfl
    | true => exact False.elim (hc.2 a ha fr.fn hx path)

/-- Same slice obligations as holds_full_of_slice. In HaleCore these two
    proofs could share the extraction of EdgeSlice and its closure. -/
theorem effects_full {s m : Model} {src : Group} {atoms : List Atom}
    {v : Via} {av : List Fn} {d : Option Phase} {S : List Fn}
    (hg : s.groups = m.groups) (hp : s.phaseOf = m.phaseOf)
    (hl : s.directEffects = m.directEffects) (he : s.effects = m.effects)
    (ok : sliceOk s m v av (m.roots src d) S = true)
    (hs : Claim.holds s (.forbidReachesEffects src atoms v av d)) :
    Claim.holds m (.forbidReachesEffects src atoms v av d) := by
  simp only [sliceOk, Bool.and_eq_true, List.all_eq_true] at ok
  obtain ⟨⟨sub, kept⟩, closed⟩ := ok
  let K : Fn → Prop := fun f => f ∈ m.roots src d ∨ f ∈ S
  have slice : EdgeSlice s m K := {
    sub := fun e h => by simpa using sub e h
    kept := fun e h hk => by
      have := kept e h
      rcases hk with k | k <;> simp [k] at this <;> exact this
    groups := hg
    phaseOf := hp
    directEffects := hl
    effects := he }
  refine holds_of_slice_forbidReachesEffects slice (fun _ h => Or.inl h) ?_ hs
  intro a b hk
  rintro ⟨e, he', sel, rfl, rfl, hav⟩
  have hh := closed e he'
  have src' : ((m.roots src d).contains e.src || S.contains e.src) = true := by
    rcases hk with k | k <;> simp [k]
  have hav' : av.contains e.dst = false := by simpa using hav
  simp only [src', sel, hav', Bool.not_false, Bool.and_true, Bool.not_true,
    Bool.false_or, Bool.or_eq_true] at hh
  rcases hh with h | h
  · exact Or.inl (by simpa using h)
  · exact Or.inr (by simpa using h)
/-- If no direct row has any of the atoms, the exclusion holds on
    every path. The kernel only needs the rows, even on a cyclic graph. -/
theorem absent_effects {m : Model} {src : Group} {atoms : List Atom}
    {v : Via} {av : List Fn} {d : Option Phase}
    (h : m.directEffects.any (fun r => r.atoms.any (fun a => atoms.contains a)) = false) :
    Claim.holds m (.forbidReachesEffects src atoms v av d) := by
  have quiet (f : Fn) : m.carriesAny f atoms = false := by
    cases hx : m.carriesAny f atoms with
    | false => rfl
    | true =>
      unfold Model.carriesAny at hx
      obtain ⟨r, hr, hit⟩ := List.any_eq_true.mp hx
      have bad : m.directEffects.any (fun r => r.atoms.any (fun a => atoms.contains a)) = true :=
        List.any_eq_true.mpr ⟨r, hr, (Bool.and_eq_true _ _).mp hit |>.2⟩
      rw [h] at bad
      contradiction
  exact ⟨fun f _ _ => quiet f, fun _ _ f hf => by rw [quiet f] at hf; contradiction⟩
end HaleCore
