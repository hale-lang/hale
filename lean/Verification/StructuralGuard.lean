/- A property of every request reached by call-by-value evaluation.
   This includes requests reached inside another call. -/
namespace HaleIR.Structural
variable {Req : Type → Type}

/-- A result together with a checked invariant on all calls leading to it. -/
structure AtCalls (body : Bodies Req) (P : (A : Type) → Req A → Prop)
    {A : Type} (c : Code Req A) (v : A) : Prop where
  runs : Runs body c v
  holds : ∀ q, Makes body c q → P q.1 q.2

namespace AtCalls
variable {body : Bodies Req} {P : (A : Type) → Req A → Prop} {A B : Type}

theorem ret (v : A) : AtCalls body P (.ret v) v :=
  ⟨.ret v, fun _ h => nomatch h⟩

theorem invoke {r : Req A} {v : A} (inside : AtCalls body P (body A r) v)
    (ok : P A r) : AtCalls body P (.call r) v := by
  refine ⟨.invoke inside.runs, fun q reached => ?_⟩
  cases reached with
  | call => exact ok
  | inside h => exact inside.holds _ h

theorem bind {c : Code Req A} {k : A → Code Req B} {x y}
    (first : AtCalls body P c x) (next : AtCalls body P (k x) y) :
    AtCalls body P (.bind c k) y := by
  refine ⟨.bind first.runs next.runs, fun q reached => ?_⟩
  cases reached with
  | first h => exact first.holds _ h
  | next run h =>
    rw [run.unique first.runs] at h
    exact next.holds _ h

theorem select {p : Prop} [Decidable p] {t f : Code Req A} {x y}
    (yes : AtCalls body P t x) (no : AtCalls body P f y) :
    AtCalls body P (.guard p t f) (if p then x else y) := by
  refine ⟨.select yes.runs no.runs, fun q reached => ?_⟩
  cases reached with
  | yes _ h => exact yes.holds _ h
  | no _ h => exact no.holds _ h

end AtCalls
end HaleIR.Structural
