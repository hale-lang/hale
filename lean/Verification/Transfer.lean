open HaleCore
namespace HaleWasm

/-- This pilot supports unfiltered forbid-reaches-effects only.
    A region relates a Wasm function index to a Hale function index.
    Many target nodes may implement one source function. -/
abbrev Region := List (Nat × Fn)
def both : Via := ⟨true,true⟩

/-- If a node calls the host, charge its source owner. Any other call
    must stay with that owner or follow a model edge. Reject gaps. -/
def ok (img : Image) (m : Model) (atoms : List Atom) (R : Region) : Bool :=
  R.all fun (i,f) =>
    match calls img i with
    | none => false
    | some js => js.all fun j =>
      if j == 0 then m.carriesAny f atoms
      else R.any fun (k,g) =>
        k == j && (f == g || (stepTargets m both [] f).contains g)

/-- A bad target path implies a source root or reachable function carrying
    the selected effect. No target-specific claim is assumed. -/
theorem reflect_path {img : Image} {m : Model} {atoms : List Atom} {R : Region}
    (valid : ok img m atoms R = true) {i : Nat} (bad : Exposed img i) :
    ∀ f, (i,f) ∈ R → ∃ b, (f = b ∨ ReachPos m both [] f b) ∧
      m.carriesAny b atoms = true := by
  have row := List.all_eq_true.mp valid
  induction bad with
  | unknown hx =>
    intro f hf
    have h := row (_,f) hf
    simp [hx] at h
  | host hx hz =>
    intro f hf
    have h := row (_,f) hf
    simp only [hx, List.all_eq_true] at h
    exact ⟨f, Or.inl rfl, by simpa using h 0 hz⟩
  | @via i js j hx hj _ ih =>
    intro f hf
    have h := row (i,f) hf
    simp only [hx, List.all_eq_true] at h
    have hop := h j hj
    by_cases h0 : j = 0
    · exact ⟨f, Or.inl rfl, by simpa [h0] using hop⟩
    simp [h0, List.any_eq_true] at hop
    obtain ⟨k, g, hg, hkj, hfg⟩ := hop
    subst k
    obtain ⟨b, path, eff⟩ := ih g hg
    refine ⟨b, ?_, eff⟩
    rcases hfg with eq | st
    · subst g; exact path
    · have hstep : Step m both [] f g := mem_stepTargets.mp st
      right
      refine ⟨g, hstep, ?_⟩
      rcases path with eq | ⟨c, gc, cb⟩
      · subst b; exact Reach.refl _
      · have prepend : ∀ {x}, Reach m both [] c x → Reach m both [] g x := by
          intro x reach
          induction reach with
          | refl => exact Reach.step (Reach.refl g) gc
          | step _ step ih' => exact Reach.step ih' step
        exact prepend cb

/-- Per-build evidence has no claim ordinal. A single region proof can
    serve several laws with the same observation and mapped entry. -/
theorem transfer {img : Image} {m : Model} {atoms : List Atom} {R : Region}
    {src : Group} {f : Fn}
    (law : (Claim.forbidReachesEffects src atoms both [] none).holds m)
    (root : f ∈ m.roots src none)
    (entry : (img.entry,f) ∈ R)
    (valid : ok img m atoms R = true) :
    ¬ Exposed img img.entry := by
  intro bad
  obtain ⟨b, path, effect⟩ := reflect_path valid bad f entry
  rcases path with eq | chain
  · subst b
    exact Bool.noConfusion ((law.1 f root rfl).symm.trans effect)
  · exact law.2 f root b effect chain

/-- A bounded worklist proposes a candidate region. Its output has no
    authority. The entry and every edge still have to pass `ok`. -/
def visit (img : Image) (todo seen : List Nat) : Nat → List Nat
  | 0 => seen
  | fuel + 1 =>
    match todo with
    | [] => seen
    | i :: rest =>
      if seen.contains i then visit img rest seen fuel
      else visit img ((calls img i).getD [] ++ rest) (i :: seen) fuel

def candidate (img : Image) (owner : Fn) : Region :=
  (visit img [img.entry] [] 64).map fun i => (i,owner)

/-- This is a structural property of the export on the supplied bytes.
    It is conditional on the decoder profile and external Wasm validation. -/
def isolated (b : Bytes) (name : List Nat) : Prop :=
  ∃ img, load b name = some img ∧ ¬ Exposed img img.entry

end HaleWasm
