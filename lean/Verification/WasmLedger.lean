namespace HaleWasm
open HaleCommand
open Trace (Storage inside)
abbrev Input (I : Type) := Storage → Nat → Option I

def getField (heap : Storage) (p n : Nat) : Option Nat := do
  guard (inside heap p n && p+n ≤ heap.next && heap.next ≤ 2^32)
  let value ← HaleCommand.load p n heap.world.memory
  guard (value < 2^(8*n))
  return value

variable {I : Type}

-- Replay the actual order of calls, successful checks and output.
-- Each call is decoded against its own pre-call memory.
inductive Seen (I : Type) where
  | call (index : Nat) (input : I) (result : BitVec 64)
  | passed
  | printed
  deriving DecidableEq

def actual (decode : Input I) : Mark → Option (Seen I)
  | .passed => some .passed
  | .printed => some .printed
  | .call c => do
    let [p] := c.args | none
    return .call c.target (← decode c.before p) c.result

structure Application (I : Type) where
  name : List Nat
  input : I
  value : BitVec 64

structure Script (I : Type) where
  assertions : List (Application I × Application I)
  finalCall : Application I

-- Flatten the source requests of the very applications used below.
-- The source command theorem fixes both their arguments and order.
def Script.requests {α : Type 1} (s : Script I) (expand : Application I → Option (List α)) :
    Option (List α) := do
  let calls := s.assertions.flatMap (fun (x,y) => [x,y]) ++ [s.finalCall]
  return (← calls.mapM expand).flatten

def Application.event (b : Bytes) (c : Application I) : Option (Seen I) := do
  return .call (← privateIndex b c.name) c.input c.value

def Script.expected (b : Bytes) (s : Script I) : Option (List (Seen I)) := do
  let assertions ← s.assertions.mapM fun (left,right) => do
    guard (left.value == right.value)
    return [← left.event b, ← right.event b, .passed]
  return assertions.flatten ++ [← s.finalCall.event b,.printed]

variable (b : Bytes) (decode : Input I) (s : Script I) (result : Option Report)

def validates [DecidableEq I] : Bool :=
  match result with
  | none => false
  | some r =>
    match r.calls.mapM (actual decode),s.expected b with
    | some trace,some planned =>
      decide (trace = planned ∧ r.output = ⟨.signed s.finalCall.value.toNat,[],0,0⟩)
    | _,_ => false

def Observed : Prop :=
  ∃ r trace, result = some r ∧
    r.calls.mapM (actual decode) = some trace ∧
    s.expected b = some trace ∧
    r.output = ⟨.signed s.finalCall.value.toNat,[],0,0⟩

theorem observed [DecidableEq I] (ok : validates b decode s result) :
    Observed b decode s result := by
  cases result with
  | none => contradiction
  | some r =>
    unfold validates at ok
    simp only at ok
    split at ok
    · rename_i lhs rhs run plan
      obtain ⟨rfl,h⟩ := of_decide_eq_true ok
      exact ⟨r,lhs,rfl,run,plan,h⟩
    · contradiction

theorem Observed.print {b : Bytes} {decode : Input I} {s : Script I} {result : Option Report}
    (h : Observed b decode s result) :
    HaleIR.PrintsWord stdout status (fun _ : Unit => True)
      (fun _ => result.map Report.output) (fun _ => s.finalCall.value) := by
  obtain ⟨r,_,rfl,_,_,out⟩ := h
  exact prints s.finalCall.value (src := ⟨.signed s.finalCall.value.toNat,[],0,0⟩)
    (show some r.output = _ by rw [out]) rfl rfl

end HaleWasm
