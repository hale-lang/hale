/- A unary string call consumes a live NUL-terminated input and
   returns a copy owned by the caller. The runtime contract assumes
   successful allocations, bytewise ASCII operations and a faithful
   clone. Addresses are abstract identities for tracking data flow. -/
namespace HaleText
open HaleCore

inductive Op where
  | trim | lower | upper
  deriving BEq, DecidableEq, Repr

abbrev Text := List (BitVec 8)

def space (c : BitVec 8) := [9,10,13,32].contains c.toNat

def applyOp (s : Text) : Op → Text
  | .trim => (((s.dropWhile space).reverse).dropWhile space).reverse
  | .lower => s.map fun c => if 65 ≤ c.toNat && c.toNat ≤ 90 then c+32 else c
  | .upper => s.map fun c => if 97 ≤ c.toNat && c.toNat ≤ 122 then c-32 else c

def applyAll (ops : List Op) (input : Text) := ops.foldl applyOp input

/-- Each primitive call resolves to a real site in the application's
    expanded call graph. Setup, cloning and teardown have the stated
    runtime contracts. This transfer requires an unrestricted root. -/
def sites (m : Model) (root : Fn) (route : List (Op × Fn)) : Prop :=
  ∀ pair ∈ route, Step m ⟨true,true⟩ [] root pair.2

def safe (c : Claim) (m : Model) (root : Fn) (route : List (Op × Fn)) : Prop :=
  match c with
  | .forbidReaches s d ⟨true,true⟩ [] none =>
    root ∈ m.roots s none ∧ root ∉ m.groupFns d ∧
    ∀ pair ∈ route, pair.2 ∉ m.groupFns d
  | .forbidReachesEffects s atoms ⟨true,true⟩ [] none =>
    root ∈ m.roots s none ∧ m.carriesAny root atoms = false ∧
    ∀ pair ∈ route, m.carriesAny pair.2 atoms = false
  | _ => False

def rootGroup : Claim → Option Group
  | .forbidReaches s _ ⟨true,true⟩ [] none
  | .forbidReachesEffects s _ ⟨true,true⟩ [] none => some s
  | _ => none

def bound (c : Claim) (m : Model) (root : Fn) (route : List (Op × Fn)) : Bool :=
  match rootGroup c with
  | none => false
  | some s => (m.roots s none).contains root &&
    route.all fun pair => (stepTargets m ⟨true,true⟩ [] root).contains pair.2

theorem approved {c : Claim} {m : Model} {root : Fn} {route : List (Op × Fn)}
    (law : c.holds m) (link : bound c m root route) : safe c m root route := by
  have reach (h : route.all (fun pair => (stepTargets m ⟨true,true⟩ [] root).contains pair.2)) :
      ∀ pair ∈ route, Reach m ⟨true,true⟩ [] root pair.2 := by
    intro pair mem
    have step := List.all_eq_true.mp h pair mem
    exact Reach.step (.refl _) (mem_stepTargets.mp (by simpa using step))
  cases c <;> try contradiction
  · rename_i s d v av ph
    obtain ⟨a,b⟩ := v
    cases a <;> cases b <;> cases av <;> cases ph <;> try contradiction
    obtain ⟨r,t⟩ := (Bool.and_eq_true _ _).mp link
    have hr : root ∈ m.roots s none := by simpa using r
    have start : root ∈ m.reachRoots s none [] := List.mem_filter.mpr ⟨hr, rfl⟩
    exact ⟨hr, fun bad => law root start root bad (.refl _),
      fun pair hp bad => law root start pair.2 bad (reach t pair hp)⟩
  · rename_i s atoms v av ph
    obtain ⟨a,b⟩ := v
    cases a <;> cases b <;> cases av <;> cases ph <;> try contradiction
    obtain ⟨r,t⟩ := (Bool.and_eq_true _ _).mp link
    have hr : root ∈ m.roots s none := by simpa using r
    have start : root ∈ m.reachRoots s none [] := List.mem_filter.mpr ⟨hr, rfl⟩
    have quiet (f : Fn) (path : Reach m ⟨true,true⟩ [] root f) :
        m.carriesAny f atoms = false := by
      cases bad : m.carriesAny f atoms with
      | false => rfl
      | true => exact (law root start f bad path).elim
    exact ⟨hr, quiet root (.refl _), fun pair hp => quiet _ (reach t pair hp)⟩

def refines (c : Claim) (m : Model) (root : Fn) (route : List (Op × Fn))
    (linked : Option (List Op)) :=
  ∃ executed, linked = some executed ∧ executed = route.map Prod.fst ∧
    (∀ input, applyAll executed input = applyAll (route.map Prod.fst) input) ∧
    sites m root route ∧ safe c m root route

theorem transfer (c : Claim) (m : Model) (root : Fn) (route : List (Op × Fn))
    (linked : Option (List Op)) (law : c.holds m) (graph : bound c m root route)
    (image : linked = some (route.map Prod.fst)) : refines c m root route linked :=
  by
    refine ⟨_,image,rfl,fun _ => rfl,?_,approved law graph⟩
    unfold bound at graph
    split at graph
    · contradiction
    · intro pair h
      have edge := List.all_eq_true.mp ((Bool.and_eq_true _ _).mp graph).2 pair h
      exact mem_stepTargets.mp (by simpa using edge)

end HaleText

namespace HaleText

inductive Service where
  | enter | set | transform (op : Op) | clone | leave
  deriving Repr, BEq

def Service.arity : Service → Nat
  | .clone => 2
  | _ => 1

inductive Stage where
  | start | local | prepared | armed | borrowed | copied | finished
  deriving Repr, BEq

-- Tokens are outside both integer domains. The decoders transport
-- them through registers or locals and cannot synthesize them.
def parent := 2^64 + 2
def child := 2^64 + 1
def input := 2^64 + 100
def output := input+1

structure Flow where
  stage : Stage := .start
  value : Nat := input
  ops : List Op := []
  deriving Repr

def Flow.call (s : Flow) (k : Service) (args : List Nat) :
    Option (Flow × Option Nat) := do
  match k, args with
  | .enter, [p] =>
    guard (s.stage == .start && p == parent)
    return ({s with stage := .local},some child)
  | .set, [p] =>
    if s.stage == .local then
      guard (p == parent)
      return ({s with stage := .prepared},none)
    guard ((s.stage == .prepared || s.stage == .borrowed) && p == child)
    return ({s with stage := .armed},none)
  | .transform op, [x] =>
    guard (s.stage == .armed && x == s.value)
    let v := output+1+s.ops.length
    return (⟨.borrowed,v,op::s.ops⟩, some v)
  | .clone, [p,x] =>
    guard (s.stage == .borrowed && p == parent && x == s.value)
    return ({s with stage := .copied, value := output},some output)
  | .leave, [p] =>
    guard (s.stage == .copied && p == child)
    return ({s with stage := .finished},none)
  | _,_ => none

def Flow.finish (s : Flow) (v : Nat) : Option (List Op) := do
  guard (s.stage == .finished && v == output)
  return s.ops.reverse

end HaleText
