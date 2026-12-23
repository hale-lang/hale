namespace HaleIR

/-- Check the caller and callee at every invocation in a sequenced
program. A callee's own body changes the owner of its nested sites.
Its continuation still runs in the original caller. -/
inductive Program.Calls (allowed : Fn → Fn → Prop) : {n : Nat} → Fn → Program n → Prop where
  | result {n owner} {x : Expr n .word} : Calls allowed owner (.result x)
  | save {n owner} {x : Expr n .word} {tail : Program (n + 1)} :
      Calls allowed owner tail → Calls allowed owner (.save x tail)
  | call {n k owner fn} {body : Program k} {args : Fin k → Expr n .word}
      {tail : Program (n + 1)} :
      allowed owner fn → Calls allowed fn body → Calls allowed owner tail →
      Calls allowed owner (.call fn body args tail)
  | branch {n owner} {test : Expr n .flag} {y z : Program n} :
      Calls allowed owner y → Calls allowed owner z → Calls allowed owner (.branch test y z)

theorem Program.Calls.map {n owner} {code : Program n} {p q : Fn → Fn → Prop}
    (calls : Program.Calls p owner code) (includeSite : ∀ a b, p a b → q a b) :
    Program.Calls q owner code := by
  induction calls with
  | result => exact .result
  | save _ tail => exact .save tail
  | call site _ _ body tail => exact .call (includeSite _ _ site) body tail
  | branch _ _ y z => exact .branch y z

/-- A carried dispatch edge alone cannot witness a typed call site. -/
abbrev Selected (l : Lower) (m : Model) (a b : Fn) :=
  (⟨a, b⟩ : CallSite) ∈ l.callSites ∧ (⟨.calls, a, b, none⟩ : Edge) ∈ m.edges

abbrev CallStep (m : Model) (a b : Fn) := Step m ⟨true, false⟩ [] a b

structure CallsChecked {n : Nat} (l : Lower) (m : Model) (r : Routine n) : Prop where
  selected : Program.Calls (Selected l m) r.fn r.code
  steps : Program.Calls (CallStep m) r.fn r.code
  derived : ∀ other, derivationOk l other = true → Program.Calls (CallStep other) r.fn r.code

theorem CallsChecked.checked {n} {l : Lower} {m : Model} {r : Routine n}
    (calls : Program.Calls (Selected l m) r.fn r.code) : CallsChecked l m r :=
  ⟨calls,
    calls.map fun _ _ h => step_of_edge h.2 rfl (by simp),
    fun _ hd => calls.map fun _ _ h =>
      step_of_edge ((derivationOk_edges hd _).mp
        (call_edge_derived (List.mem_append_left _ h.1))) rfl (by simp)⟩

end HaleIR
