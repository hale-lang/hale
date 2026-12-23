/- The calls a closed source command makes. A linked program can inline
   a call or reuse the result of an equal one, so its own calls are
   not the source's one for one. Each one it does make has to be a call
   the source makes, with the same arguments. `Makes` is that relation
   for one expression and `Command.Makes` for a whole command. -/
namespace HaleIR.Structural

variable {Req : Type → Type}

/-- Evaluating the expression reaches this call. A later part of an
    expression is reached only with the value the earlier part has. -/
inductive Makes (body : Bodies Req) : {A : Type} → Code Req A → (Σ A : Type, Req A) → Prop where
  | call {A} (r : Req A) : Makes body (.call r) ⟨A,r⟩
  | inside {A} {r : Req A} {q} (m : Makes body (body A r) q) : Makes body (.call r) q
  | first {A B} {c : Code Req A} {k : A → Code Req B} {q} (m : Makes body c q) :
      Makes body (.bind c k) q
  | next {A B} {c : Code Req A} {k : A → Code Req B} {x q}
      (run : Runs body c x) (m : Makes body (k x) q) : Makes body (.bind c k) q
  | yes {A} {p : Prop} {a b : Code Req A} {q} (test : p) (m : Makes body a q) :
      Makes body (.guard p a b) q
  | no {A} {p : Prop} {a b : Code Req A} {q} (test : ¬ p) (m : Makes body b q) :
      Makes body (.guard p a b) q

/-- The expression has this value, and makes every call in the list. -/
structure Traced (body : Bodies Req) {A : Type} (c : Code Req A) (v : A)
    (calls : List (Σ A : Type, Req A)) : Prop where
  runs : Runs body c v
  makes : ∀ q ∈ calls, Makes body c q

variable {body : Bodies Req} {A B : Type}

theorem Traced.ret (v : A) : Traced body (.ret v) v [] :=
  ⟨.ret v,fun _ h => nomatch h⟩

theorem Traced.invoke {r : Req A} {v : A} {l} (h : Traced body (body A r) v l) :
    Traced body (.call r) v (⟨A,r⟩ :: l) := by
  refine ⟨.invoke h.runs,fun q m => ?_⟩
  rcases List.mem_cons.mp m with rfl | m
  · exact .call r
  · exact .inside (h.makes q m)

theorem Traced.bind {c : Code Req A} {k : A → Code Req B} {x y l m}
    (first : Traced body c x l) (next : Traced body (k x) y m) :
    Traced body (.bind c k) y (l ++ m) := by
  refine ⟨.bind first.runs next.runs,fun q h => ?_⟩
  rcases List.mem_append.mp h with h | h
  · exact .first (first.makes q h)
  · exact .next first.runs (next.makes q h)

theorem Traced.select {p : Prop} [Decidable p] {a b : Code Req A} {v w l m}
    (left : Traced body a v l) (right : Traced body b w m) :
    Traced body (.guard p a b) (if p then v else w) (if p then l else m) := by
  refine ⟨.select left.runs right.runs,fun q h => ?_⟩
  split at h
  · exact .yes ‹_› (left.makes q h)
  · exact .no ‹_› (right.makes q h)

namespace Command

/-- Executing the command reaches this call. Nothing after a failed
    check is reached. -/
inductive Makes (body : Bodies Req) : Command Req → (Σ A : Type, Req A) → Prop where
  | printed {x q} (m : Structural.Makes body x q) : Makes body (.signed x) q
  | left {x y next q} (m : Structural.Makes body x q) : Makes body (.check x y next) q
  | right {x y next a q} (run : Runs body x a) (m : Structural.Makes body y q) :
      Makes body (.check x y next) q
  | later {x y next a b q} (left : Runs body x a) (right : Runs body y b) (same : a = b)
      (m : Makes body next q) : Makes body (.check x y next) q

/-- The command prints this word, and makes every call in the list. -/
structure Traced (body : Bodies Req) (c : Command Req) (w : BitVec 64)
    (calls : List (Σ A : Type, Req A)) : Prop where
  executes : Executes body c (some w)
  makes : ∀ q ∈ calls, Makes body c q

theorem Traced.output {x : Code Req (BitVec 64)} {w l} (h : Structural.Traced body x w l) :
    Traced body (.signed x) w l :=
  ⟨.output h.runs,fun q m => .printed (h.makes q m)⟩

theorem Traced.passed {x y : Code Req (BitVec 64)} {next a b w l m n}
    (left : Structural.Traced body x a l) (right : Structural.Traced body y b m) (same : a = b)
    (rest : Traced body next w n) : Traced body (.check x y next) w (l ++ (m ++ n)) := by
  refine ⟨.passed left.runs right.runs same rest.executes,fun q h => ?_⟩
  rcases List.mem_append.mp h with h | h
  · exact .left (left.makes q h)
  rcases List.mem_append.mp h with h | h
  · exact .right left.runs (right.makes q h)
  · exact .later left.runs right.runs same (rest.makes q h)

/-- A command that prints has passed its checks. -/
theorem printed_of_check {a : BitVec 64} {p : Prop} [Decidable p] {r : Option (BitVec 64)}
    (h : some a = if p then r else none) : some a = r := by
  split at h
  · exact h
  · exact nomatch h

end Command
end HaleIR.Structural
