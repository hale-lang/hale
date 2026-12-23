/- A closed source command checks equalities in order. A successful
   result is the word passed to the printer. A failed check never
   reaches a later assertion or the printer. The target must still
   supply command, device and process observations. -/
namespace HaleIR.Structural

inductive Command (Req : Type → Type) : Type 1 where
  | signed (x : Code Req (BitVec 64))
  | check (left right : Code Req (BitVec 64)) (next : Command Req)

namespace Command

variable {Req : Type → Type}

inductive Executes (body : Bodies Req) : Command Req → Option (BitVec 64) → Prop where
  | output {x w} (result : Runs body x w) : Executes body (.signed x) (some w)
  | passed {x y next a b out} (left : Runs body x a) (right : Runs body y b)
      (same : a = b) (more : Executes body next out) :
      Executes body (.check x y next) out
  | failed {x y next a b} (left : Runs body x a) (right : Runs body y b)
      (different : a ≠ b) : Executes body (.check x y next) none

def Projects (body : Bodies Req) (command : Command Req) (expected : Option (BitVec 64)) : Prop :=
  ∀ out, Executes body command out ↔ out = expected

variable {body : Bodies Req} {x y : Code Req (BitVec 64)} {a b : BitVec 64}

theorem finish (result : Runs body x a) : Projects body (.signed x) (some a) := by
  intro out
  constructor
  · intro h
    cases h with
    | output step => exact congrArg some (step.unique result)
  · intro eq
    subst out
    exact .output result

theorem step {next : Command Req} {expected : Option (BitVec 64)}
    (left : Runs body x a) (right : Runs body y b)
    (later : Projects body next expected) :
    Projects body (.check x y next) (if a = b then expected else none) := by
  intro out
  constructor
  · intro h
    cases h with
    | passed l r eq rest =>
      rw [ite_eq_left ((left.unique l).trans (eq.trans (r.unique right)))]
      exact (later out).mp rest
    | failed l r ne =>
      rw [ite_eq_right (fun eq => ne ((l.unique left).trans (eq.trans (right.unique r))))]
  · intro eq
    subst out
    split
    · exact .passed left right ‹a = b› ((later expected).mpr rfl)
    · exact .failed left right ‹a ≠ b›

-- The result is the complete observation of this pure command fragment.
-- In particular a failed assertion and a successful print of zero differ.
def SameObservation {Other : Type → Type} (a : Bodies Req) (x : Command Req)
    (b : Bodies Other) (y : Command Other) : Prop :=
  ∀ out, Executes a x out ↔ Executes b y out

theorem Projects.transport {c : Command Req} {actual expected : Option (BitVec 64)}
    (run : Projects body c actual) (same : actual = expected) :
    Projects body c expected := same ▸ run

theorem Projects.compare {Other : Type → Type} {b : Bodies Other}
    {c : Command Req} {d : Command Other} {x y : Option (BitVec 64)}
    (first : Projects body c x) (second : Projects b d y) (same : x = y) :
    SameObservation body c b d := by
  intro out
  exact ((first.transport same) out).trans (second out).symm

end Command
end HaleIR.Structural
