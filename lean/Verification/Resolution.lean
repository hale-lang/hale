namespace HaleIR

/-- The projected declaration table retains the arity and ordered body of
each pure routine. Indices are scoped to the current application model. -/
abbrev Declarations := List (Fn × (k : Nat) × Program k)

namespace Program

/-- Both sides of a branch, all saved values, call continuations and nested
callees must be resolved. Even a call with an unused reply needs its own
binding to the named declaration. -/
inductive Resolved (table : Declarations) : {n : Nat} → Program n → Prop where
  | result {n} {x : Expr n .word} : Resolved table (.result x)
  | save {n} {x : Expr n .word} {tail : Program (n + 1)} :
      Resolved table tail → Resolved table (.save x tail)
  | call {n k} {fn : Fn} {body : Program k} {args : Fin k → Expr n .word}
      {tail : Program (n + 1)} :
      table.lookup fn = some ⟨k, body⟩ → Resolved table body → Resolved table tail →
      Resolved table (.call fn body args tail)
  | branch {n} {test : Expr n .flag} {y z : Program n} :
      Resolved table y → Resolved table z → Resolved table (.branch test y z)

/-- Redirect every call to the selected declaration, including calls in
other callees. A replacement is a closed implementation. Its own body
is inserted untouched. -/
def redirect {k : Nat} (target : Fn) (replacement : Routine k) :
    {n : Nat} → Program n → Program n
  | _, .result x => .result x
  | _, .save x tail => .save x (redirect target replacement tail)
  | _, @Program.call _ j fn body args tail =>
      if h : fn = target ∧ j = k then
        .call replacement.fn (h.2.symm ▸ replacement.code) args (redirect target replacement tail)
      else
        .call fn (redirect target replacement body) args (redirect target replacement tail)
  | _, .branch test y z =>
      .branch test (redirect target replacement y) (redirect target replacement z)

theorem Resolved.redirect_run {n k : Nat} {table : Declarations} {code : Program n}
    {original replacement : Routine k} (ok : Resolved table code)
    (bound : table.lookup original.fn = some ⟨k, original.code⟩)
    (agree : SameWord original.code.run replacement.code.run) :
    ∀ ρ, run (redirect original.fn replacement code) ρ = run code ρ := by
  induction ok with
  | result => intro ρ; rfl
  | save _ ih => intro ρ; rw [redirect, run, ih, run]
  | @call n j fn body args tail declared _ _ inner outer =>
      intro ρ
      rw [redirect]
      by_cases hit : fn = original.fn
      · rw [hit, bound] at declared
        obtain ⟨rfl, same⟩ := Sigma.mk.inj (Option.some.inj declared)
        have exactBody := eq_of_heq same
        rw [dite_eq_left ⟨hit, rfl⟩, run, outer, run, ← exactBody]
        rw [agree.at_input]
      · rw [dite_eq_right (fun h => hit h.1), run, outer, run, inner]
  | branch _ _ yes no => intro ρ; rw [redirect, run, run, yes, no]

end Program

/-- Replacing a resolved dependency by a routine returning the same
word on all arguments preserves the caller’s projected result. -/
structure Substitutable {n : Nat} (table : Declarations) (r : Routine n) (b : Body n) : Prop where
  declared : table.lookup r.fn = some ⟨n, r.code⟩
  closed : Program.Resolved table r.code
  preserves : ∀ {k} (original replacement : Routine k),
    table.lookup original.fn = some ⟨k, original.code⟩ →
    SameWord original.code.run replacement.code.run →
    Projects {r with code := r.code.redirect original.fn replacement} b

theorem Projects.substitutable {n : Nat} {table : Declarations} {r : Routine n} {b : Body n}
    (base : Projects r b) (declared : table.lookup r.fn = some ⟨n, r.code⟩)
    (closed : Program.Resolved table r.code) : Substitutable table r b :=
  ⟨declared, closed, fun _ _ bound agree =>
    ⟨base.1, fun ρ h => (closed.redirect_run bound agree ρ).trans (base.2 ρ h)⟩⟩

/-- A guarantee for every resolved caller in this table. The dependency
and replacement are both checked declarations. The conclusion concerns
the execution of the transformed caller, with no claim of equivalence
for allocation, stack, effects or any other observation. -/
structure Replaces {k : Nat} (table : Declarations) (original replacement : Routine k) : Prop where
  source : table.lookup original.fn = some ⟨k, original.code⟩
  sourceClosed : Program.Resolved table original.code
  provider : table.lookup replacement.fn = some ⟨k, replacement.code⟩
  providerClosed : Program.Resolved table replacement.code
  agree : SameWord original.code.run replacement.code.run
  inCaller : ∀ {n} {caller : Routine n} {b : Body n}, Substitutable table caller b →
    Projects {caller with code := caller.code.redirect original.fn replacement} b

theorem Substitutable.replaces {k : Nat} {table : Declarations}
    {original replacement : Routine k} {a b : Body k}
    (source : Substitutable table original a) (provider : Substitutable table replacement b)
    (agree : SameWord original.code.run replacement.code.run) : Replaces table original replacement :=
  ⟨source.declared, source.closed, provider.declared, provider.closed, agree,
    fun caller => caller.preserves original replacement source.declared agree⟩

end HaleIR
