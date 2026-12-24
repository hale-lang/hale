/- Check all syntactic calls, including unused results, repeated calls
   and calls in pure suffixes. A call enters the target before resuming
   in its original caller. Retain order and multiplicity independently
   of the return and memory observation. -/
namespace HaleIR.Buffer.Source
open HaleCore

def programSites (owner : Fn) : {n : Nat} → Program n → List CallSite
  | _, .result _ => []
  | _, .save _ tail => programSites owner tail
  | _, .call fn body _ tail =>
      ⟨owner, fn⟩ :: (programSites fn body ++ programSites owner tail)
  | _, .branch _ y z => programSites owner y ++ programSites owner z

def Code.sites (owner : Fn) : {n : Nat} → Code n → List CallSite
  | _, .pure body => programSites owner body
  | _, .range _ _ _ tail | _, .iteration tail | _, .done tail | _, .save _ tail
  | _, .load _ _ tail | _, .store _ _ _ tail => Code.sites owner tail
  | _, .call fn body _ tail =>
      ⟨owner, fn⟩ :: (Code.sites fn body ++ Code.sites owner tail)
  | _, .branch _ y z => Code.sites owner y ++ Code.sites owner z

def Code.Calls (p : Fn → Fn → Prop) (owner : Fn) : {n : Nat} → Code n → Prop
  | _, .pure body => Program.Calls p owner body
  | _, .range _ _ _ tail | _, .iteration tail | _, .done tail | _, .save _ tail
  | _, .load _ _ tail | _, .store _ _ _ tail => Code.Calls p owner tail
  | _, .call fn body _ tail =>
      p owner fn ∧ Code.Calls p fn body ∧ Code.Calls p owner tail
  | _, .branch _ y z => Code.Calls p owner y ∧ Code.Calls p owner z

variable {p : Fn → Fn → Prop} {owner : Fn} {n : Nat}

theorem pure_calls {body : Program n}
    (h : ∀ s ∈ programSites owner body, p s.owner s.callee) :
    Program.Calls p owner body := by
  induction body generalizing owner with
  | result => exact .result
  | save _ _ ih => exact .save (ih h)
  | call _ _ _ _ inner outer =>
    simp only [programSites, List.forall_mem_cons, List.forall_mem_append] at h
    exact .call h.1 (inner h.2.1) (outer h.2.2)
  | branch _ _ _ y z =>
    simp only [programSites, List.forall_mem_append] at h
    exact .branch (y h.1) (z h.2)

theorem Code.calls {code : Code n}
    (h : ∀ s ∈ code.sites owner, p s.owner s.callee) : code.Calls p owner := by
  induction code generalizing owner with
  | pure body => exact pure_calls h
  | range _ _ _ _ ih | iteration _ ih | done _ ih | save _ _ ih
  | load _ _ _ ih | store _ _ _ _ ih => exact ih h
  | call _ _ _ _ inner outer =>
    simp only [Code.sites, List.forall_mem_cons, List.forall_mem_append] at h
    exact ⟨h.1, inner h.2.1, outer h.2.2⟩
  | branch _ _ _ y z =>
    simp only [Code.sites, List.forall_mem_append] at h
    exact ⟨y h.1, z h.2⟩

variable {s : Shape} {r : Routine s} {l : Lower} {m : Model} {expected : List CallSite}
  {model : Semantics} {value : Expr s.reads.length .word}
  {update : View → HaleMemory.Bytes → HaleMemory.Bytes}

structure Bound (l : Lower) (m : Model) (owner : Fn) (expected : List CallSite)
    (r : Routine s) (model : Semantics) (value : Expr s.reads.length .word)
    (update : View → HaleMemory.Bytes → HaleMemory.Bytes) : Prop extends Checked r model value update where
  targets : r.body.sites owner = expected
  selected : r.body.Calls (Selected l m) owner
  steps : r.body.Calls (CallStep m) owner
  derived : ∀ other, derivationOk l other = true → r.body.Calls (CallStep other) owner

theorem Checked.bind (run : Checked r model value update)
    (targets : r.body.sites owner = expected)
    (ok : expected.all (fun s => decide (Selected l m s.owner s.callee)) = true) :
    Bound l m owner expected r model value update := by
  have selected : ∀ site ∈ r.body.sites owner, Selected l m site.owner site.callee := by
    rw [targets]
    exact fun site mem => of_decide_eq_true (List.all_eq_true.mp ok site mem)
  refine ⟨run, targets, Code.calls selected, Code.calls ?_, fun other hd => Code.calls ?_⟩
  · exact fun site mem => step_of_edge (selected site mem).2 rfl (by simp)
  · exact fun site mem => step_of_edge ((derivationOk_edges hd _).mp
      (call_edge_derived (List.mem_append_left _ (selected site mem).1))) rfl (by simp)

end HaleIR.Buffer.Source
