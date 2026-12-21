/- Expanded slices retain the outgoing edges needed for a particular
   reachability claim. Check every possible last step on that slice.
   This stronger local test needs no transitive closure certificate. -/
namespace HaleExpanded
open HaleCore

def safeGroup (m : Model) (s d : Group) (v : Via) (av : List Fn) (during : Option Phase) : Bool :=
  (m.reachRoots s during av).all (fun a => !(m.groupFns d).contains a) &&
  m.edges.all fun e =>
    !(m.groupFns d).contains e.dst || !v.selects e.kind || av.contains e.dst

def safeEffects (m : Model) (s : Group) (atoms : List Atom) (v : Via)
    (av : List Fn) (during : Option Phase) : Bool :=
  m.directEffects.all fun r =>
    !(r.atoms.any fun a => atoms.contains a) || av.contains r.fn ||
    (!(m.roots s during).contains r.fn &&
      m.edges.all fun e => e.dst != r.fn || !v.selects e.kind)

theorem group_sound {m : Model} {s d : Group} {v : Via} {av : List Fn}
    {during : Option Phase} (h : safeGroup m s d v av during) :
    Claim.holds m (.forbidReaches s d v av during) := by
  have ⟨roots, edges⟩ := (Bool.and_eq_true _ _).mp h
  intro a ha b hb path
  cases path with
  | refl => simpa [hb] using List.all_eq_true.mp roots a ha
  | step _ last =>
    obtain ⟨e,he,via,_,dst,free⟩ := last
    have step := List.all_eq_true.mp edges e he
    simp [dst,via,hb,free] at step

theorem effects_sound {m : Model} {s : Group} {atoms : List Atom} {v : Via}
    {av : List Fn} {during : Option Phase} (h : safeEffects m s atoms v av during) :
    Claim.holds m (.forbidReachesEffects s atoms v av during) := by
  have safe (b : Fn) (bad : m.carriesAny b atoms = true) (free : b ∉ av) :
      b ∉ m.roots s during ∧ ∀ e ∈ m.edges, e.dst = b → v.selects e.kind = false := by
    obtain ⟨r,hr,hit⟩ := List.any_eq_true.mp bad
    have ⟨name,touches⟩ := (Bool.and_eq_true _ _).mp hit
    have eq := beq_iff_eq.mp name
    have row := List.all_eq_true.mp h r hr
    simp only [touches] at row
    simp [eq,free,List.all_eq_true] at row
    exact ⟨row.1,fun e he dst => by simpa [dst] using row.2 e he⟩
  intro a ha b bad path
  cases path with
  | refl =>
    have ⟨root, free⟩ := List.mem_filter.mp ha
    exact (safe a bad (by simpa using free)).1 root
  | step _ last =>
    obtain ⟨e,he,via,_,dst,free⟩ := last
    have := (safe _ bad free).2 e he dst
    simp [via] at this

def check (c : Claim) (m : Model) : Bool :=
  match c with
  | .forbidReaches s d v av during => safeGroup m s d v av during
  | .forbidReachesEffects s atoms v av during => safeEffects m s atoms v av during
  | _ => false

theorem sound (c : Claim) (m : Model) (h : check c m = true) : c.holds m := by
  cases c <;> try contradiction
  · exact group_sound h
  · exact effects_sound h

end HaleExpanded
