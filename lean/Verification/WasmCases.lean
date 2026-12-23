namespace HaleWasm
open HaleCommand

-- Closed arithmetic around application calls, including a literal
-- operand. Keep calls with their evaluated arguments, in source order.
structure Operand (I : Type) where
  applications : List (Application I)
  value : BitVec 64

structure Checks (I : Type) where
  tests : List (Operand I × Operand I)
  final : Operand I

inductive Decision where
  | success (v : BitVec 64)
  | failure (passed : Nat) (actual expected : BitVec 64)
  deriving DecidableEq

def Decision.word : Decision → Option (BitVec 64)
  | .success v => some v
  | .failure .. => none

variable {I : Type}

structure Plan (I : Type) where
  checks : List (Seen I)
  last : List (Seen I)
  result : Decision

def Checks.plan (b : Bytes) (s : Checks I) : Option (Plan I) := do
  let mut log := []
  let mut count := 0
  for (x,y) in s.tests do
    let left ← x.applications.mapM (Application.event b)
    let right ← y.applications.mapM (Application.event b)
    log := log ++ left ++ right
    if x.value != y.value then return ⟨log,[],.failure count x.value y.value⟩
    log := log ++ [.passed]
    count := count+1
  return ⟨log,← s.final.applications.mapM (Application.event b),.success s.final.value⟩

def Plan.diagnostics (n : Nat) (x y : BitVec 64) : List Diagnostic → Bool
  | [.message _,.earlier k] => n == k
  | [.message _,.expected a,.actual b,.earlier k] => n == k && y.toNat == a && x.toNat == b
  | _ => false

-- The source projection substitutes immutable lets. A computed word
-- may be shared by the last comparison and the printer. In this case
-- require that exact call to have occurred in the last check.
def Plan.shares [DecidableEq I] (p : Plan I) : Bool :=
  match p.last, p.checks.reverse with
  | [x], .passed::y::_ => x == y
  | _,_ => false

def Plan.accepts [DecidableEq I] (p : Plan I) (decode : Input I) : Completion → Bool
  | .printed r =>
    match p.result, r.calls.mapM (actual decode) with
    | .success v,some calls =>
      decide (r.output = ⟨.signed v.toNat,[],0,0⟩) &&
      (calls == p.checks ++ p.last ++ [.printed] ||
       (p.shares && calls == p.checks ++ [.printed]))
    | _,_ => false
  | .stopped r =>
    match p.result, r.calls.mapM (actual decode) with
    | .failure n x y,some calls =>
      r.status == 1 && r.passes == n && calls == p.checks && Plan.diagnostics n x y r.diagnostics
    | _,_ => false

variable [DecidableEq I] (b : Bytes) (s : Checks I) (decode : Input I)
    (out : Option Completion) (word : Option (BitVec 64))

def accounted : Bool :=
  match s.plan b,out with
  | some p,some r => p.result.word == word && p.accepts decode r
  | _,_ => false

-- Refusal by the reader cannot be a source-level assertion failure.
-- The witness records the actual outcome and exact checked prefix.
def Accounts : Prop :=
  ∃ p r, s.plan b = some p ∧ out = some r ∧ p.result.word = word ∧ p.accepts decode r = true

theorem accounts (h : accounted b s decode out word = true) : Accounts b s decode out word := by
  cases hp : s.plan b with
  | none => simp [accounted,hp] at h
  | some p =>
    cases hr : out with
    | none => simp [accounted,hp,hr] at h
    | some r =>
      simp [accounted,hp,hr] at h
      exact ⟨p,r,hp,rfl,h⟩

theorem Accounts.stopped {b : Bytes} {s : Checks I} {decode : Input I} {out : Option Completion}
    (h : Accounts b s decode out none) :
    ∃ r n x y, out = some (.stopped r) ∧ r.status = 1 ∧ r.passes = n ∧
      Plan.diagnostics n x y r.diagnostics = true := by
  obtain ⟨p,r,_,hr,eq,h⟩ := h
  cases result : p.result with
  | success v => simp [result,Decision.word] at eq
  | failure n x y =>
    cases r with
    | printed r => simp [Plan.accepts,result] at h
    | stopped r =>
      refine ⟨r,n,x,y,hr,?_⟩
      cases read : r.calls.mapM (actual decode) with
      | none => simp [Plan.accepts,result,read] at h
      | some calls =>
        simp only [Plan.accepts,result,read,Bool.and_eq_true,beq_iff_eq] at h
        exact ⟨h.1.1.1,h.1.1.2,h.2⟩

theorem Accounts.printed {b : Bytes} {s : Checks I} {decode : Input I} {out : Option Completion}
    {x : BitVec 64} (h : Accounts b s decode out (some x)) :
    ∃ r, out = some (.printed r) ∧ r.output = ⟨.signed x.toNat,[],0,0⟩ := by
  obtain ⟨p,r,_,hr,eq,h⟩ := h
  cases result : p.result with
  | failure n a b => simp [result,Decision.word] at eq
  | success v =>
    simp [result,Decision.word] at eq
    subst v
    cases r with
    | stopped r => simp [Plan.accepts,result] at h
    | printed r =>
      refine ⟨r,hr,?_⟩
      cases read : r.calls.mapM (actual decode) with
      | none => simp [Plan.accepts,result,read] at h
      | some calls =>
        simp only [Plan.accepts,result,read,Bool.and_eq_true] at h
        exact of_decide_eq_true h.1
end HaleWasm
