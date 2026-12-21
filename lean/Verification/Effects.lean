import HaleCore

/-! These proofs concern the model. Classification of direct effects and
    correspondence with runtime operations remain assumptions. -/
namespace HaleCore

theorem effects_runs {P : Prog} {m : Model} (hd : derivationOk P.lower m = true)
    {s : Group} {atoms : List Atom} {v : Via} {av : List Fn} {d : Option Phase}
    (hc : (Claim.forbidReachesEffects s atoms v av d).holds m)
    {c : Config} (he : Exec P c) :
    ∀ fr ∈ c.running, ∀ a ∈ m.roots s d, InScope v av a fr →
      m.carriesAny fr.fn atoms = false := by
  intro fr hf a ha hs
  obtain ⟨root, path⟩ := inScope_reach hd ((exec_wf he).1 fr hf) ha hs
  cases hx : m.carriesAny fr.fn atoms with
  | false => rfl
  | true => exact (hc a root fr.fn hx path).elim

theorem effects_full {s m : Model} {src : Group} {atoms : List Atom}
    {v : Via} {av : List Fn} {d : Option Phase} {S : List Fn}
    (hg : s.groups = m.groups) (hp : s.phaseOf = m.phaseOf)
    (hl : s.directEffects = m.directEffects) (he : s.effects = m.effects)
    (ok : sliceOk s m v av (m.reachRoots src d av) S = true)
    (hs : Claim.holds s (.forbidReachesEffects src atoms v av d)) :
    Claim.holds m (.forbidReachesEffects src atoms v av d) := by
  obtain ⟨slice, closed⟩ := sliceOk_sound hg hp hl he ok
  exact holds_of_slice_forbidReachesEffects slice (fun _ ha => Or.inl ha) closed hs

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
  exact fun _ _ f hf => by rw [quiet f] at hf; contradiction
end HaleCore
