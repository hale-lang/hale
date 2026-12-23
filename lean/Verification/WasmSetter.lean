/- The linked Wasm caller-arena setter. The accepted footprint comes
   from symbolic stack execution. The concrete interpreter below uses
   actual i32 operands and the shared byte memory. -/
namespace HaleWasm.Setter
open HaleMemory

inductive Op where
  | const (v : BitVec 32)
  | param
  | store (off : Nat)
  deriving Repr

private def decode (b : HaleWasm.Bytes) (p stop : Nat) : Nat → Option (List Op)
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let op := byte b p
    if op == 0x0b then
      guard (p+1 == stop)
      return []
    let (x,q) ← read b (p+1)
    if op == 0x41 then
      guard (byte b (q-1) < 0x40 && x < 2^32)
      return .const (BitVec.ofNat 32 x) :: (← decode b q stop fuel)
    if op == 0x20 then
      guard (x == 0)
      return .param :: (← decode b q stop fuel)
    guard (op == 0x36 && x ≤ 2)
    let (off,r) ← read b q
    return .store off :: (← decode b r stop fuel)

def project (b : HaleWasm.Bytes) (name : List Nat) : Option (List Op) := do
  let s ← namedBody b name 0 false
  guard (byte b s.lo == 0)
  decode b (s.lo+1) s.hi 8

-- The effective address adds the memarg offset without i32 wrapping.
-- The module check below bounds every store by the initial memory size.
def run (arg : BitVec 32) : List Op → List (BitVec 32) → HaleMemory.Bytes → Option HaleMemory.Bytes
  | [], [], m => some m
  | .const n :: ops, xs, m => run arg ops (n :: xs) m
  | .param :: ops, xs, m => run arg ops (arg :: xs) m
  | .store off :: ops, v :: a :: xs, m =>
    run arg ops xs (replace m ⟨a.toNat+off,4⟩ (octets v.toNat))
  | _, _, _ => none

private inductive Operand where
  | const (n : BitVec 32)
  | param

private def Operand.eval (arg : BitVec 32) : Operand → BitVec 32
  | .const n => n
  | .param => arg

private def stores : List Op → List Operand → Option (List Nat)
  | [], [] => some []
  | .const n :: ops, xs => stores ops (.const n :: xs)
  | .param :: ops, xs => stores ops (.param :: xs)
  | .store off :: ops, .param :: .const a :: xs =>
    (stores ops xs).map ((a.toNat+off) :: ·)
  | _, _ => none

private theorem sound (arg : BitVec 32) (ops : List Op) (xs : List Operand)
    (m : HaleMemory.Bytes) (writes : List Nat) (h : stores ops xs = some writes) :
    run arg ops (xs.map (Operand.eval arg)) m =
      some (writes.foldl (fun mem a => replace mem ⟨a,4⟩ (octets arg.toNat)) m) := by
  induction ops generalizing xs m writes with
  | nil =>
    cases xs <;> simp [stores] at h
    subst writes
    rfl
  | cons op ops ih =>
    cases op with
    | const n => exact ih (.const n :: xs) m writes h
    | param => exact ih (.param :: xs) m writes h
    | store off =>
      match xs with
      | .param :: .const a :: tail =>
        simp only [stores, Option.map_eq_some_iff] at h
        obtain ⟨ws,hw,rfl⟩ := h
        exact ih tail (replace m ⟨a.toNat+off,4⟩ (octets arg.toNat)) ws hw
      | [] | [.param] | .const _ :: _ | .param :: .param :: _ => contradiction

end HaleWasm.Setter

namespace HaleWasm
open HaleMemory Setter

def setSlot (b : Bytes) (name : List Nat) : Option Nat := do
  let code ← project b name
  let [off] ← stores code [] | none
  let size ← memorySize b
  guard (off > 0 && off%4 == 0 && off+4 ≤ size)
  return off

/-- A successful check identifies one in-bounds slot. For every
    argument and initial byte heap the decoded run returns with that
    word installed, leaving every byte outside the slot unchanged. -/
def Installs (b : Bytes) (name : List Nat) : Prop :=
    ∃ code off size, project b name = some code ∧ setSlot b name = some off ∧
      memorySize b = some size ∧ 0 < off ∧ off%4 = 0 ∧ off+4 ≤ size ∧
      ∀ (arg : BitVec 32) (m : HaleMemory.Bytes), ∃ m',
        Setter.run arg code [] m = some m' ∧ readLE m' off 4 = arg.toNat ∧
        ∀ p, ¬ (HaleMemory.Span.mk off 4).contains p → m' p = m p

theorem setSlot_runs {b : Bytes} {name : List Nat}
    (h : (setSlot b name).isSome = true) : Installs b name := by
  unfold Installs
  unfold setSlot at h
  cases hc : project b name with
  | none => simp [hc] at h
  | some code =>
    cases hs : stores code [] with
    | none => simp [hc,hs] at h
    | some writes =>
      match writes with
      | [] | _ :: _ :: _ => simp [hc,hs] at h
      | [off] =>
        cases hm : memorySize b with
        | none => simp [hc,hs,hm] at h
        | some size =>
          simp [hc,hs,hm,guard] at h
          split at h
          next ok =>
            refine ⟨code,off,size,rfl,by simp [setSlot,hc,hs,hm,guard,ok],rfl,
              ok.1.1,ok.1.2,ok.2,?_⟩
            intro arg m
            refine ⟨replace m ⟨off,4⟩ (octets arg.toNat), sound arg code [] m [off] hs, ?_, ?_⟩
            · rw [readWritten, Nat.mod_eq_of_lt (show arg.toNat < 256^4 from arg.isLt)]
            · exact fun _ hp => outside hp _ _
          next => contradiction

end HaleWasm
