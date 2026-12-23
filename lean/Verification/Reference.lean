/- A linked entry against the typed model's own evaluator. The reference
   is a specification's body as the application model records it, and
   the obligation is that the entry returns the value that body
   evaluates to on every input. No instruction, register or target
   appears in it: whatever reads the linked code supplies `run`. -/
namespace HaleReference
open HaleCore HaleIR

/-- What an entry owes its reference. -/
def Computes {n : Nat} (run : List (BitVec 64) → Option (BitVec 64)) (spec : Expr n .word) : Prop :=
  ∀ ρ : Inputs n, run (List.ofFn ρ) = some (eval ρ spec)

/-- Where each function is named once, two entries for one function
    are one entry. -/
theorem same_entry {n : Nat} : ∀ (entries : List (Body n)), (entries.map Body.fn).Nodup →
    ∀ a ∈ entries, ∀ b ∈ entries, a.fn = b.fn → a = b := by
  intro entries
  induction entries with
  | nil => intro _ a ha; cases ha
  | cons x xs ih =>
    intro once a ha b hb same
    rw [List.map_cons, List.nodup_cons] at once
    rcases List.mem_cons.mp ha with first | inside
    · rcases List.mem_cons.mp hb with other | within
      · rw [first, other]
      · exact absurd (List.mem_map.mpr ⟨b, within, first ▸ same.symm⟩ : x.fn ∈ xs.map Body.fn)
          once.1
    · rcases List.mem_cons.mp hb with other | within
      · exact absurd (List.mem_map.mpr ⟨a, inside, other ▸ same⟩ : x.fn ∈ xs.map Body.fn) once.1
      · exact ih once.2 a inside b within same

/-- One member's agreement with the reference, read out of the model's
    theorem. The member is the entry at `i`. The entries name each
    function once, which is decided on the list, so the body the
    theorem speaks of for that function is the body at `i`. -/
theorem member {n : Nat} {m : Model} {g : Group} {spec : Body n} {entries : List (Body n)}
    (h : Refines m g spec entries) (i : Nat) (hi : i < entries.length)
    (inGroup : (entries[i]).fn ∈ m.groupFns g)
    (once : (entries.map Body.fn).Nodup) (ρ : Inputs n) :
    eval ρ (entries[i]).code = eval ρ spec.code := by
  obtain ⟨e', he, same, agree⟩ := h.2 _ inGroup
  rw [← same_entry entries once e' he _ (List.getElem_mem hi) same]
  exact agree ρ

/-- The obligation from its two halves: the entry computes its own
    model body, and the model proves that body against the reference. -/
theorem computes {n : Nat} {run : List (BitVec 64) → Option (BitVec 64)} {code spec : Expr n .word}
    (linked : Computes run code) (agree : ∀ ρ, eval ρ code = eval ρ spec) : Computes run spec :=
  fun ρ => (linked ρ).trans (congrArg some (agree ρ))

end HaleReference
