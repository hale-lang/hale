/- One call owns a live receiver. Offset zero belongs to the runtime.
   All accesses are aligned 64-bit cells selected by the actual layout.
   The decoder threads stores forward, including read-after-write. -/
namespace HaleWord

structure Cells where
  offsets : List Nat
  values : List Expr

def Cells.initial (offsets : List Nat) : Option Cells := do
  guard (!offsets.isEmpty && offsets.length ≤ 64 && offsets.eraseDups == offsets &&
    offsets.all (fun o => o ≥ 8 && o%8 == 0 && o < 2^32))
  return ⟨offsets, (List.range offsets.length).map Expr.input⟩

def Cells.load (m : Cells) (off : Nat) := m.values[m.offsets.idxOf off]?

def Cells.store (m : Cells) (off : Nat) (e : Expr) : Option Cells := do
  let i := m.offsets.idxOf off
  guard (i < m.values.length)
  return {m with values := m.values.set i e}

abbrev Update := Option (List Expr)

def step (code : Update) (xs : List W) : Option (List W) := do
  (← code).mapM (Expr.eval xs)

/-- Heap and header are one byte-addressed store. A view supplies a
    base, a live allocation limit and the expected arena handle. -/
structure Receiver where
  base : Nat
  arena : Nat
  capacity : Nat
  live : Bool
  memory : HaleMemory.Bytes

open HaleMemory

def Receiver.words (s : Receiver) (offs : List Nat) := gather s.memory s.base offs

def Receiver.put (s : Receiver) (offs : List Nat) (ws : List W) : Receiver :=
  {s with memory := scatter s.memory s.base offs ws}

def Receiver.geometry (s : Receiver) (bits : Nat) (offs : List Nat) : Bool :=
  s.live && s.base != 0 && s.arena != 0 && s.arena < 2^bits && s.base%8 == 0 &&
    s.base + s.capacity ≤ 2^bits && (bits == 32 || bits == 64) &&
    8 ≤ s.capacity && offs.all fun o => o ≥ 8 && o%8 == 0 && o+8 ≤ s.capacity

def Receiver.ready (s : Receiver) (bits : Nat) (offs : List Nat) : Bool :=
  s.geometry bits offs && readLE s.memory s.base (bits/8) == s.arena

def Receiver.plan (s : Receiver) (bits : Nat) (offs : List Nat) (arity : Nat)
    (code : Update) (args : List W) : Option (List W) := do
  guard (s.ready bits offs && args.length == arity)
  let after ← step code (s.words offs ++ args)
  guard (after.length == offs.length)
  return after

def Receiver.call (s : Receiver) (bits : Nat) (offs : List Nat) (arity : Nat)
    (code : Update) (args : List W) : Option Receiver :=
  (s.plan bits offs arity code args).map (s.put offs)

theorem Receiver.commit {s : Receiver} {bits arity : Nat} {offs : List Nat} {code : Update}
    {args after : List W} (ok : s.ready bits offs) (n : args.length = arity)
    (h : step code (s.words offs ++ args) = some after) (size : after.length = offs.length) :
    s.call bits offs arity code args = some (s.put offs after) := by
  simp [call,plan,ok,n,h,size,guard]

/-- Postcondition of a complete method, with no restriction on the
    contents of the header, padding, neighboring fields or other objects
    beyond readiness. An arbitrary disjoint byte interval can be read
    or modified on either side of the commit. -/
def Receiver.preserves (s t : Receiver) (bits : Nat) (offs : List Nat) (after : List W) :=
  t.ready bits offs = true ∧ t.words offs = after ∧
  (∀ b, apart s.base offs b →
    readLE t.memory b.start b.size = readLE s.memory b.start b.size ∧
    ∀ v, scatter (replace s.memory b v) s.base offs after = replace t.memory b v) ∧
  ∀ other fields, separate s.base offs other fields → ∀ vs,
    scatter (scatter s.memory other fields vs) s.base offs after =
      scatter t.memory other fields vs

theorem Receiver.frame {s : Receiver} {bits : Nat} {offs : List Nat} {after : List W}
    (ok : s.ready bits offs) (layout : distinct offs) (size : after.length = offs.length) :
    s.preserves (s.put offs after) bits offs after := by
  have g := (Bool.and_eq_true _ _).mp ok
  have safe : apart s.base offs ⟨s.base,bits/8⟩ := by
    have geo := g.1
    simp only [geometry,Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq,
      List.all_eq_true, decide_eq_true_eq] at geo
    intro o mem
    have span := geo.2 o mem
    have width := geo.1.1.2
    left
    simp only [Span.stop,cell]
    omega
  refine ⟨?_,gather_scatter layout size _,?_,?_⟩
  · have header : readLE (s.put offs after).memory s.base (bits/8) = readLE s.memory s.base (bits/8) :=
      read_scatter safe _ _
    exact (Bool.and_eq_true _ _).mpr ⟨g.1,by change (readLE (s.put offs after).memory s.base (bits/8) == s.arena) = true; rw [header]; exact g.2⟩
  · intro b h
    exact ⟨read_scatter h _ _,fun v => scatter_frame h _ v _⟩
  · intro other fields h vs
    exact scatter_commute h _ _ vs

theorem Receiver.retired (s : Receiver) (bits : Nat) (offs : List Nat) (arity : Nat)
    (code : Update) (args : List W) :
    ({s with live := false} : Receiver).call bits offs arity code args = none := by
  simp [call,plan,ready,geometry,guard]

/-- Re-read the receiver on each invocation. A commit may change a
    later call's precondition or its inputs, even at another base. -/
structure Invocation where
  view : Receiver
  bits : Nat
  offs : List Nat
  arity : Nat
  code : Update
  args : List W

namespace Invocation

def prepare (a : Invocation) (m : Bytes) :=
  ({a.view with memory := m} : Receiver).plan a.bits a.offs a.arity a.code a.args

def run (a : Invocation) (m : Bytes) :=
  (a.prepare m).map (scatter m a.view.base a.offs)

theorem run_call (a : Invocation) (m : Bytes) : a.run m =
    (({a.view with memory := m} : Receiver).call a.bits a.offs a.arity a.code a.args).map
      Receiver.memory := by
  simp [run,prepare,Receiver.call,Receiver.put,Function.comp_def]

def independent (a b : Invocation) :=
  separate a.view.base a.offs b.view.base b.offs ∧
  apart a.view.base a.offs ⟨b.view.base,b.bits/8⟩ ∧
  apart b.view.base b.offs ⟨a.view.base,a.bits/8⟩

theorem independent.symm {a b : Invocation} (h : independent a b) : independent b a :=
  ⟨fun i hi j hj => (h.1 j hj i hi).symm,h.2.2,h.2.1⟩

theorem stable {a b : Invocation} (h : independent a b) (m : Bytes) (vs : List W) :
    a.prepare (scatter m b.view.base b.offs vs) = a.prepare m := by
  have header : readLE (scatter m b.view.base b.offs vs) a.view.base (a.bits/8) =
      readLE m a.view.base (a.bits/8) := read_scatter h.2.2 m vs
  have same : gather (scatter m b.view.base b.offs vs) a.view.base a.offs =
      gather m a.view.base a.offs := by
    apply List.map_congr_left
    intro i hi
    exact congrArg (BitVec.ofNat 64) (read_scatter (h.symm.1 i hi) m vs)
  simp only [prepare,Receiver.plan,Receiver.ready,Receiver.geometry,Receiver.words,header,same]
  rfl

/-- Serializing independent commits in either order yields the same
    result, including rejection. Both read their own input snapshots. -/
theorem exchange {a b : Invocation} (h : independent a b) (m : Bytes) :
    (a.run m).bind b.run = (b.run m).bind a.run := by
  cases ha : a.prepare m <;> cases hb : b.prepare m <;>
    simp [run,ha,hb,stable h,stable h.symm,scatter_commute h.1]

end Invocation

/-- One thread's caller slot, separate from the receiver's own arena.
    The linked setter changes only the resolved slot. A platform loader
    supplies the native TLS base or Wasm linear memory. -/
abbrev Slots (bits : Nat) := Nat → BitVec bits

def install {bits : Nat} (setter : Option Nat) (old : Slots bits)
    (caller : BitVec bits) : Option (Slots bits) :=
  setter.map fun off address => if address = off then caller else old address

def setup {bits : Nat} (setter : Option Nat) (old : Slots bits)
    (caller : BitVec bits) (s : Receiver) (offs : List Nat) (arity : Nat)
    (code : Update) (args : List W) : Option (Slots bits × Receiver) := do
  let next ← install setter old caller
  let out ← s.call bits offs arity code args
  return (next,out)

theorem setup_correct {bits arity : Nat} {offs : List Nat} {setter : Option Nat}
    {s t : Receiver} {code : Update} {args : List W}
    (valid : setter.isSome = true)
    (h : s.call bits offs arity code args = some t)
    (old : Slots bits) (caller : BitVec bits) :
    ∃ off, setter = some off ∧ setup setter old caller s offs arity code args =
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
