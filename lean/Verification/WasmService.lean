namespace HaleWasm.Trace
open HaleTrace

-- Record request and reply pointers cross the Wasm32 method boundary.
-- Reads and writes remain visible, including any copy to the caller's
-- arena. There is no implicit successful answer for a stuck path.
private def recordEntry (b : Bytes) (f : Nat) : Option (Module × Span) := do
  let m ← openModule b
  let body ← entryBody m f [96,2,127,127,1,127]
  return (m,body)

-- The exact code range of the method called at a dispatch site.
def serviceSpan (b : Bytes) (f : Nat) : Option Span :=
  (recordEntry b f).map Prod.snd

private def serviceAt (b : Bytes) (f : Nat) : Option Tree := do
  let (m,body) ← recordEntry b f
  let initial ← start b body [127,127]
  let targets ← calls m (arenaCalls ++ [
    (symbol "lotus_arena_alloc",[127,126,126],true),
    (symbol "lotus_arena_alloc_reusable",[127,126,126],true),
    (symbol "lotus_arena_contains_ptr",[127,127],true)])
  return follow b body.hi targets 512 {initial with result := .ptr}

def service (b : Bytes) (name : List Nat) : Tree :=
  ((privateIndex b name).bind (serviceAt b)).getD (.stuck 0)

def returns : Tree → Bool
  | .ret _ => true
  | .step _ rest => returns rest
  | .branch _ y n => returns y && returns n
  | _ => false

theorem returns_all {t : Tree} (h : returns t = true)
    (e : Env) (i : Nat) (w : Nat → Nat) : (t.run 128 e i w).2 = .ret := by
  induction t generalizing i w with
  | step ev rest ih => exact ih h _ _
  | branch c y n iy ino =>
    simp [returns] at h
    rw [Tree.run]
    split
    · exact iy h.1 _ _
    · exact ino h.2 _ _
  | ret => rfl
  | _ => contradiction

theorem hasReply {t : Tree} (h : returns t = true) (e : Env) :
    ∃ p, t.value 128 e 0 (fun _ => 8) = some p :=
  Option.isSome_iff_exists.mp ((value_isSome 128 e t 0 _).mpr (returns_all h e _ _))

end HaleWasm.Trace

namespace HaleWasm.Trace
def allocationTargets (b : Bytes) : List Int :=
  ["lotus_arena_alloc","lotus_arena_alloc_reusable"].filterMap fun name =>
    (privateIndex b (symbol name)).map Int.ofNat
end HaleWasm.Trace
namespace HaleWasm.Trace
open HaleTrace

structure Runtime where
  query : Int
  set : Int
  create : Int
  release : Int
  contains : Int
  alloc : List Int

-- -1 cannot be a Wasm call. The reader checks the signature of every
-- resolved role, rejects aliases, and admits no other call targets.
def runtime (b : Bytes) : Runtime :=
  let id := fun s : String =>
    ((privateIndex b (s.toList.map Char.toNat)).map Int.ofNat).getD (-1)
  ⟨id "lotus_caller_arena_or_global",id "lotus_set_caller_arena",
   id "lotus_arena_create_subregion",id "lotus_arena_destroy",
   id "lotus_arena_contains_ptr",allocationTargets b⟩

end HaleWasm.Trace
