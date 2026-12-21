/- One call owns a live receiver. Offset zero belongs to the runtime.
   All accesses are aligned 64-bit cells selected by the actual layout.
   The decoder threads stores forward, including read-after-write. -/
namespace HaleWord

structure Cells where
  offsets : List Nat
  values : List Expr

def Cells.initial (offsets : List Nat) : Option Cells := do
  guard (!offsets.isEmpty && offsets.length ≤ 64 && offsets.eraseDups == offsets &&
    offsets.all (fun o => o > 0 && o%8 == 0 && o ≤ 8*offsets.length))
  return ⟨offsets, (List.range offsets.length).map Expr.input⟩

def Cells.load (m : Cells) (off : Nat) := m.values[m.offsets.idxOf off]?

def Cells.store (m : Cells) (off : Nat) (e : Expr) : Option Cells := do
  let i := m.offsets.idxOf off
  guard (i < m.values.length)
  return {m with values := m.values.set i e}

abbrev Update := Option (List Expr)

def step (code : Update) (xs : List W) : Option (List W) := do
  (← code).mapM (Expr.eval xs)

/-- A serialized invocation holds the receiver exclusively. The runtime
    owns the header and all addresses outside the projected field window. -/
structure Receiver where
  base : Nat
  arena : Nat
  capacity : Nat
  live : Bool
  words : List W
  rest : Nat → W

def Receiver.ready (s : Receiver) (bits count : Nat) : Prop :=
  s.live = true ∧ s.base ≠ 0 ∧ s.arena ≠ 0 ∧ s.arena < 2^bits ∧ s.base % 8 = 0 ∧
  s.base + s.capacity ≤ 2^bits ∧ 8*(count+1) ≤ s.capacity ∧ s.words.length = count

def Receiver.call (s : Receiver) (bits fields arity : Nat) (code : Update)
    (args : List W) : Option Receiver :=
  if s.live && s.base != 0 && s.arena != 0 && s.arena < 2^bits && s.base%8 == 0 &&
     s.base + s.capacity ≤ 2^bits && 8*(fields+1) ≤ s.capacity &&
     s.words.length == fields && args.length == arity then
    (step code (s.words ++ args)).map fun ws => {s with words := ws}
  else none

theorem Receiver.commit {s : Receiver} {bits fields arity : Nat} {code : Update}
    {args after : List W} (ok : s.ready bits fields) (n : args.length = arity)
    (h : step code (s.words ++ args) = some after) :
    s.call bits fields arity code args = some {s with words := after} := by
  rcases ok with ⟨a,b,c,d,e,f,g,u⟩
  simp [call, a,b,c,d,e,f,g,u,n,h]

theorem Receiver.frame {s t : Receiver} {bits fields arity : Nat} {code : Update}
    {args : List W} (h : s.call bits fields arity code args = some t) :
    s.rest = t.rest ∧ s.base = t.base ∧ s.arena = t.arena ∧ s.capacity = t.capacity := by
  unfold call at h
  split at h
  · simp at h
    obtain ⟨_,_,rfl⟩ := h
    simp
  · contradiction

theorem Receiver.retired (s : Receiver) (bits fields arity : Nat)
    (code : Update) (args : List W) :
    ({s with live := false} : Receiver).call bits fields arity code args = none := by
  simp [call]

/-- One thread's caller slot, separate from the receiver's own arena.
    The linked setter changes only the resolved slot. A platform loader
    supplies the native TLS base or Wasm linear memory. -/
abbrev Slots (bits : Nat) := Nat → BitVec bits

def install {bits : Nat} (setter : Option Nat) (old : Slots bits)
    (caller : BitVec bits) : Option (Slots bits) :=
  setter.map fun off address => if address = off then caller else old address

def setup {bits : Nat} (setter : Option Nat) (old : Slots bits)
    (caller : BitVec bits) (s : Receiver) (fields arity : Nat)
    (code : Update) (args : List W) : Option (Slots bits × Receiver) := do
  let next ← install setter old caller
  let out ← s.call bits fields arity code args
  return (next,out)

theorem setup_correct {bits fields arity : Nat} {setter : Option Nat}
    {s t : Receiver} {code : Update} {args : List W}
    (valid : setter.isSome = true)
    (h : s.call bits fields arity code args = some t)
    (old : Slots bits) (caller : BitVec bits) :
    ∃ off, setter = some off ∧ setup setter old caller s fields arity code args =
      some ((fun a => if a = off then caller else old a), t) := by
  cases setter with
  | none => contradiction
  | some off => exact ⟨off,rfl,by simp [setup,install,h]⟩

end HaleWord


namespace HaleWord

/-- Contract for successful, serial subregion calls. Child tokens are
    fresh for the duration of the call. Reuse after retirement is allowed.
    The allocator's implementation and allocation success are premises. -/
structure Regions where
  parent : W
  children : List W

def Regions.create (r : Regions) (child : W) : Option Regions := do
  guard (r.parent != 0 && child != 0 && r.parent != child && !r.children.contains child)
  return {r with children := child :: r.children}

def Regions.release (r : Regions) (child : W) : Option Regions := do
  let top::rest := r.children | none
  guard (top == child)
  return {r with children := rest}

def Regions.withChild (r : Regions) (child : W) (code : Option Expr) (xs : List W) :
    Option (W × Regions) := do
  let inside ← r.create child
  let result ← run code xs
  return (result, ← inside.release child)

theorem Regions.balanced (r : Regions) (child : W) (code : Option Expr)
    (xs : List W) (value : W) (ok : (r.create child).isSome = true)
    (h : run code xs = some value) : r.withChild child code xs = some (value,r) := by
  unfold withChild
  unfold create at ok ⊢
  unfold guard at ok ⊢
  split at ok
  · rename_i hvalid
    rw [ite_eq_left hvalid]
    simp [release, guard, h]
  · contradiction

theorem Regions.stale (r : Regions) (child : W) (absent : child ∉ r.children) :
    r.release child = none := by
  cases r with
  | mk parent children =>
    cases children with
    | nil => rfl
    | cons first tail =>
      simp at absent
      simp [release, guard, Ne.symm absent.1]
end HaleWord
