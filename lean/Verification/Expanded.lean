/- Expanded slices retain the outgoing edges needed for a particular
   reachability claim. Check every possible last step on that slice.
   This stronger local test needs no transitive closure certificate. -/
namespace HaleExpanded
open HaleCore

theorem lastStep {m : Model} {v : Via} {av : List Fn} {a b : Fn}
    (h : ReachPos m v av a b) : ∃ x, Step m v av x b := by
  obtain ⟨c,hc,rest⟩ := h
  cases rest with
  | refl => exact ⟨a,hc⟩
  | step _ h => exact ⟨_,h⟩

def safeGroup (m : Model) (d : Group) (v : Via) (av : List Fn) : Bool :=
  m.edges.all fun e =>
    !(m.groupFns d).contains e.dst || !v.selects e.kind || av.contains e.dst

def safeEffects (m : Model) (s : Group) (atoms : List Atom) (v : Via)
    (av : List Fn) (during : Option Phase) : Bool :=
  m.directEffects.all fun r =>
    !(r.atoms.any fun a => atoms.contains a) || av.contains r.fn ||
    (!(m.roots s during).contains r.fn &&
      m.edges.all fun e => e.dst != r.fn || !v.selects e.kind)

theorem group_sound {m : Model} {s d : Group} {v : Via} {av : List Fn}
    {during : Option Phase} (h : safeGroup m d v av) :
    Claim.holds m (.forbidReaches s d v av during) := by
  intro a _ b hb path
  obtain ⟨_,e,he,via,_,rfl,free⟩ := lastStep path
  have step := List.all_eq_true.mp h e he
  simp [via,hb,free] at step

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
  constructor
  · intro a ha unmasked
    cases hit : m.carriesAny a atoms with
    | false => rfl
    | true => exact ((safe a hit (by simpa using unmasked)).1 ha).elim
  · intro _ _ b bad path
    obtain ⟨_,e,he,via,_,dst,free⟩ := lastStep path
    have := (safe b bad free).2 e he dst
    simp [via] at this

def check (c : Claim) (m : Model) : Bool :=
  match c with
  | .forbidReaches _ d v av _ => safeGroup m d v av
  | .forbidReachesEffects s atoms v av during => safeEffects m s atoms v av during
  | _ => false

theorem sound (c : Claim) (m : Model) (h : check c m = true) : c.holds m := by
  cases c <;> try contradiction
  · exact group_sound h
  · exact effects_sound h

end HaleExpanded
