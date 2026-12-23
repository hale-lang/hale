/- Ordered source-level execution of a bounded sampling loop. Local
   expressions use the same typed terms and interpreter as the update.
   Source variable names have already been resolved to slot numbers. -/
namespace HaleIR.Sampling.Command

open Host

variable {k n : Nat}

/-- Exactly one draw per update. Local bindings before the draw cannot
    read its result. An assignment supplies the original argument list,
    including the expression in the accumulator position. -/
inductive Block (k : Nat) : Bool → Nat → Type where
  | bind {seen : Bool} {n : Nat} (value : Expr n .word) (rest : Block k seen (n+1)) : Block k seen n
  | draw {n : Nat} (limit : Nat) (rest : Block k true (n+1)) : Block k false n
  | assign {n : Nat} (callee : Body k) (args : Fin k → Expr n .word) : Block k true n

def extend (ρ : Inputs n) (x : BitVec 64) : Inputs (n+1) :=
  fun i => if h : i.val < n then ρ ⟨i.val, h⟩ else x

def indices (p : Position) : Inputs n :=
  fun i => BitVec.ofNat 64 (p.getD i.val 0)

def Block.bound : {n : Nat} → Block k false n → Nat
  | _, .bind _ next => next.bound
  | _, .draw limit _ => limit

def Block.callee : {b : Bool} → {n : Nat} → Block k b n → Body k
  | _, _, .bind _ next => next.callee
  | _, _, .draw _ next => next.callee
  | _, _, .assign f _ => f

def Block.arguments : {b : Bool} → {n : Nat} → Block k b n → Inputs n → Nat → Inputs k
  | _, _, .bind x next, ρ, r => next.arguments (extend ρ (eval ρ x)) r
  | _, _, .draw _ next, ρ, r => next.arguments (extend ρ (BitVec.ofNat 64 r)) r
  | _, _, .assign _ args, ρ, _ => fun i => eval ρ (args i)

/-- Range indices precede the mutable word and the inner counter.
    Each iteration starts a fresh local scope. The counter increments
    from zero, independently of the value supplied by the host. -/
def iterations (body : Block k false (n+2)) (p : Position) :
    Nat → Nat → List Nat → BitVec 64 → Option (List Event × BitVec 64)
  | _, 0, [], acc => some ([], acc)
  | j, len+1, r :: rest, acc =>
    if r < body.bound then do
      let ρ := extend (extend (indices p) acc) (BitVec.ofNat 64 j)
      let next := eval (body.arguments ρ r) body.callee.code
      let (events, last) ← iterations body p (j+1) len rest next
      return (.draw body.bound r :: events, last)
    else none
  | _, _, _, _ => none

inductive Ranges (k : Nat) : Nat → Type where
  | loop {n : Nat} (limit : Nat) (body : Ranges k (n+1)) : Ranges k n
  | cell {n : Nat} (init : Expr n .word) (count : Nat)
      (step : Block k false (n+2)) (signed : Expr (n+1) .word) : Ranges k n

inductive Literal where
  | text (s : String)
  | signed (x : BitVec 64)

def Literal.line : Literal → String
  | .text s => s
  | .signed x => toString x.toInt

structure Source (k : Nat) where
  prefixLines : List Literal
  ranges : Ranges k 0

def gather (body : Nat → Option (List Event)) : List Nat → Option (List Event)
  | [] => some []
  | x :: xs => do
    let here ← body x
    let rest ← gather body xs
    return here ++ rest

def walk (t : Tape) : {n : Nat} → Ranges k n → Position → Option (List Event)
  | _, .loop limit body, p => gather (fun i => walk t body (p ++ [i])) (List.range limit)
  | _, .cell init count step out, p => do
    let (events, x) ← iterations step p 0 count (t p) (eval (indices p) init)
    let value := eval (extend (indices p) x) out
    return events ++ [.line (toString (value : BitVec 64).toInt)]

def events (source : Source k) (t : Tape) : Option (List Event) := do
  let body ← walk t source.ranges []
  return (source.prefixLines.map Literal.line).map Event.line ++ body

/-- The typed command determines the requests and print values. Driver
    responses determine the completed prefix, error and post-state. -/
def Executes {σ ε} (source : Source k) (h : Driver σ ε) (s : σ) (t : Tape) (out : Outcome σ ε) :=
  ∃ xs, events source t = some xs ∧ Host.run h s xs = out

/-- The projected step must preserve every original argument, including
    the evolving accumulator, for every counter, draw and coordinate.
    An equality of lists lets the kernel compare a finite signature. -/
structure Step (d : Sweep k) (body : Block k false (n+2)) : Prop where
  bound : body.bound = d.domain
  callee : body.callee = d.update
  inputs : ∀ (p : Position) (j r : Nat) (a : BitVec 64),
    List.ofFn (body.arguments (extend (extend (indices p) a) (BitVec.ofNat 64 j)) r) =
    List.ofFn (put (d.environment p r) d.slot a)

inductive Covers (d : Sweep k) : {n : Nat} → Ranges k n → List Nat → Prop where
  | loop {n limit : Nat} {rest : List Nat} {body : Ranges k (n+1)} : Covers d body rest →
      Covers d (.loop limit body) (limit :: rest)
  | cell {n : Nat} {init : Expr n .word} {step : Block k false (n+2)} {out : Expr (n+1) .word} :
      (∀ p, eval (indices p) init = (0 : BitVec 64)) → Step d step →
      (∀ p x, eval (extend (indices p) x) out = x) →
      Covers d (.cell init d.draws step out) []

variable {d : Sweep k} {body : Block k false (n+2)}

theorem Step.arguments (pr : Step d body) (p : Position) (j r : Nat) (a : BitVec 64) :
    body.arguments (extend (extend (indices p) a) (BitVec.ofNat 64 j)) r =
      put (d.environment p r) d.slot a := by
  funext i
  have eq := congrArg (fun xs => xs[i.val]?) (pr.inputs p j r a)
  simpa only [List.getElem?_ofFn, dite_eq_left i.isLt, Option.some.injEq] using eq

theorem repeated (pr : Step d body) (p : Position) (xs : List Nat)
    (safe : ∀ r ∈ xs, r < d.domain) (j : Nat) (a : BitVec 64) :
    iterations body p j xs.length xs a =
      some (xs.map (Event.draw d.domain), Sampling.run d.update d.slot a (xs.map (d.environment p))) := by
  induction xs generalizing j a with
  | nil => rfl
  | cons r xs ih =>
    have head := safe r (by simp)
    have rest := ih (fun x hx => safe x (by simp [hx]))
    simp only [List.length_cons, iterations, pr.bound, head, ite_true, pr.callee, pr.arguments,
      rest, List.map_cons]
    rfl

theorem gather_eq {f : Nat → Option (List Event)} {g : Nat → List Event}
    {xs : List Nat} (ok : ∀ i ∈ xs, f i = some (g i)) :
    gather f xs = some (xs.flatMap g) := by
  induction xs with
  | nil => rfl
  | cons i xs ih =>
    rw [gather, ok i (by simp), ih (fun x hx => ok x (by simp [hx])), List.flatMap_cons]
    rfl

def atPoint (d : Sweep k) (t : Tape) (p : Position) :=
  (t p).map (Event.draw d.domain) ++ [.line (toString (d.pixel p (t p)))]

theorem traverse {a : Ranges k n} {dims : List Nat} {t : Tape}
    (shape : Covers d a dims) (p : Position)
    (ok : ∀ q ∈ positions dims, (t (p ++ q)).length = d.draws ∧
      ∀ r ∈ t (p ++ q), r < d.domain) :
    walk t a p = some ((positions dims).flatMap (fun q => atPoint d t (p ++ q))) := by
  induction shape generalizing p with
  | loop more ih =>
    rw [walk, positions, List.flatMap_assoc]
    apply gather_eq
    intro i hi
    rw [List.flatMap_map]
    simpa only [List.append_assoc, List.cons_append, List.nil_append] using
      ih (p ++ [i]) (by
        intro q hq
        simpa using ok (i :: q) (by
          rw [positions, List.mem_flatMap]
          exact ⟨i, hi, List.mem_map.mpr ⟨q, hq, rfl⟩⟩))
  | cell init step printed =>
    obtain ⟨len, bound⟩ := ok [] (by simp [positions])
    rw [List.append_nil] at len bound
    have iter := repeated step p (t p) bound 0 0
    rw [len] at iter
    simp only [walk, init, iter, positions, List.flatMap_cons, List.flatMap_nil,
      List.append_nil, atPoint, Sweep.pixel, printed]
    rfl

theorem iteration_input {p : Position} {xs : List Nat} {j len a z}
    (ok : iterations body p j len xs a = some z) :
    xs.length = len ∧ ∀ r ∈ xs, r < body.bound := by
  induction xs generalizing len j a z with
  | nil =>
    cases len
    · simp
    · contradiction
  | cons r xs ih =>
    cases len with
    | zero => contradiction
    | succ len =>
      rw [iterations] at ok
      split at ok
      · obtain ⟨_, more, _⟩ := Option.bind_eq_some_iff.mp ok
        obtain ⟨length, safe⟩ := ih more
        simp [length, ‹r < body.bound›]
        exact safe
      · contradiction

theorem gather_input {f : Nat → Option (List Event)} {xs : List Nat} {out}
    (ok : gather f xs = some out) : ∀ x ∈ xs, ∃ events, f x = some events := by
  induction xs generalizing out with
  | nil => simp
  | cons a xs ih =>
    rw [gather] at ok
    obtain ⟨_, here, rest⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_, more, _⟩ := Option.bind_eq_some_iff.mp rest
    intro x hx
    rcases List.mem_cons.mp hx with rfl | h
    · exact ⟨_, here⟩
    · exact ih more x h

theorem traverse_input {a : Ranges k n} {dims : List Nat} {t : Tape}
    (shape : Covers d a dims) {p : Position} {out} (ok : walk t a p = some out) :
    ∀ q ∈ positions dims, (t (p ++ q)).length = d.draws ∧
      ∀ r ∈ t (p ++ q), r < d.domain := by
  induction shape generalizing p out with
  | loop more ih =>
    rw [walk] at ok
    intro q hq
    rw [positions, List.mem_flatMap] at hq
    obtain ⟨i, hi, h⟩ := hq
    obtain ⟨tail, member, rfl⟩ := List.mem_map.mp h
    obtain ⟨_, ran⟩ := gather_input ok i hi
    simpa using ih ran tail member
  | cell init step printed =>
    rw [walk] at ok
    obtain ⟨_, ran, _⟩ := Option.bind_eq_some_iff.mp ok
    intro q hq
    have eq : q = [] := by simpa [positions] using hq
    rw [eq, List.append_nil, ← step.bound]
    exact iteration_input ran

/-- A driver supplies successive batches of answers to fresh source
    invocations. The final error is observable. On success the next
    invocation uses the post-state of the current one. -/
def Follows {σ ε} (source : Source k) (h : Driver σ ε) (draws : Nat) :
    σ → Nat → Tape → List (Outcome σ ε) → Prop
  | _, 0, _, xs => xs = []
  | s, n+1, t, xs => ∃ out more, xs = out :: more ∧
    Executes source h s (fun p => (t p).take draws) out ∧
    (if out.failure.isSome then more = []
     else Follows source h draws out.state n (fun p => (t p).drop draws) more)

theorem history {source : Source k}
    (ordered : ∀ t, d.valid t → events source t = some (schedule d t))
    {σ ε} {h : Driver σ ε} {s : σ} {f t xs} (ok : Recording.Fits d f t) :
    Follows source h d.draws s f t xs ↔ xs = Recording.record d h s f t := by
  induction f generalizing s t xs with
  | zero => rfl
  | succ n ih =>
    obtain ⟨valid, rest⟩ := Recording.split_tape ok
    rw [Follows, Recording.record]
    constructor
    · rintro ⟨out, more, rfl, ⟨plan, ran, effect⟩, tail⟩
      change events source (Recording.first d t) = some plan at ran
      rw [ordered _ valid] at ran
      subst out
      cases Option.some.inj ran
      apply congrArg (_ :: ·)
      split at tail
      · rw [ite_eq_left ‹_›]
        exact tail
      · rw [ite_eq_right ‹_›]
        exact (ih rest).mp tail
    · rintro rfl
      refine ⟨_, _, rfl, ⟨_, ordered _ valid, rfl⟩, ?_⟩
      split
      · rfl
      · exact (ih rest).mpr rfl

structure Projects (source : Source k) (d : Sweep k) (spec : Body k) : Prop where
  accepted : ∀ t, (∃ xs, events source t = some xs) ↔ d.valid t
  ordered : ∀ t, d.valid t → events source t = some (schedule d t)
  histories : ∀ {σ ε} {h : Driver σ ε} {s f t xs}, Recording.Fits d f t →
    (Follows source h d.draws s f t xs ↔ xs = Recording.record d h s f t)
  outcomes : ∀ {σ ε} {h : Driver σ ε} {s t out}, d.valid t →
    (Executes source h s t out ↔ Observed h s (plan d spec t) out)

theorem project {source : Source k} {spec : Body k}
    (header : source.prefixLines.map Literal.line = d.prefixLines)
    (shape : Covers d source.ranges d.axes) (trace : Host.Certified d spec) :
    Projects source d spec := by
  have ordered (t) (ok : d.valid t) : events source t = some (schedule d t) := by
    have done := traverse (t := t) shape [] (by simpa [Sweep.valid, Sweep.rows] using ok)
    simp only [List.nil_append] at done
    rw [events, done, header]
    rfl
  refine ⟨?_, ordered, history ordered, ?_⟩
  · intro t
    constructor
    · rintro ⟨_, result⟩
      unfold events at result
      obtain ⟨_, ok, _⟩ := Option.bind_eq_some_iff.mp result
      simpa [Sweep.valid, Sweep.rows] using traverse_input shape ok
    · exact fun valid => ⟨_, ordered t valid⟩
  intro σ ε h s t out ok
  rw [Executes, ordered t ok, ← trace.outcomes ok]
  simp

end HaleIR.Sampling.Command
