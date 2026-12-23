import Language.Handles

/-! # Ownership of bytes

A handle establishes the lifetime of an arena. The allocation map adds
an identity and byte index for each byte the allocator gives out. The
identity is unique within one arena generation. Addresses are modular.
These rules apply to any layout and to unaligned word accesses. -/

namespace HaleCore.Ownership

abbrev Address := BitVec 64

structure Allocation where
  arena : Arena
  id : Nat
deriving DecidableEq

structure Slot where
  allocation : Allocation
  index : Nat
deriving DecidableEq

abbrev Bytes := Address → Option (Allocation × Nat)

/-- Every byte, including the last, must lie in the designated allocation. -/
def WordAt (heap : Bytes) (a : Address) (s : Slot) : Prop :=
  ∀ k : Address, k < 8 → heap (a+k) = some (s.allocation, 8*s.index + k.toNat)

variable {heap : Bytes} {a b : Address} {s t : Slot}

theorem WordAt.distance (left : WordAt heap a s) (right : WordAt heap b t)
    (different : s ≠ t) : 8 ≤ b - a := by
  apply Classical.byContradiction
  intro hn
  have h : b - a < 8 := by bv_omega
  have x := left _ h
  have y := right 0 (by decide)
  have eq : a + (b - a) = b := by bv_omega
  rw [eq] at x
  rw [show b + 0 = b by bv_omega, x] at y
  obtain ⟨ha, hi⟩ := Prod.mk.inj (Option.some.inj y)
  have bound : (b - a).toNat < 8 := by bv_omega
  rw [show (0 : Address).toNat = 0 by rfl] at hi
  have same : s.index = t.index := by omega
  exact different (by cases s; cases t; simp_all)

theorem WordAt.apart (left : WordAt heap a s) (right : WordAt heap b t)
    (different : s ≠ t) : 8 ≤ b - a ∧ 8 ≤ a - b :=
  ⟨left.distance right different, right.distance left (Ne.symm different)⟩

/-- A foreign holder must have both an arena handle and a recorded
loan for this allocation. A loan can be narrower than the arena. -/
abbrev Loans := Allocation → Instance → Prop

structure Permission (P : Prog) (c : Config) (loans : Loans) (i : Instance)
    (alloc : Allocation) : Prop where
  handle : Held P c i alloc.arena
  grant : i = alloc.arena.inst ∨ loans alloc i

def Private (loans : Loans) (alloc : Allocation) : Prop := ∀ i, ¬ loans alloc i

def Reaches (P : Prog) (c : Config) (heap : Bytes) (loans : Loans) (i : Instance)
    (x : Address) : Prop :=
  ∃ alloc k, heap x = some (alloc,k) ∧ Permission P c loans i alloc

variable {P : Prog} {c : Config} {loans : Loans} {i : Instance}

theorem WordAt.exclusive (word : WordAt heap a s) (closed : Private loans s.allocation)
    {k : Address} (hk : k < 8) (ref : Reaches P c heap loans i (a + k)) :
    Live c s.allocation.arena ∧ i = s.allocation.arena.inst := by
  obtain ⟨alloc, _, hit, ref⟩ := ref
  rw [word k hk] at hit
  cases (Prod.mk.inj (Option.some.inj hit)).1
  exact ⟨arena_lifetime ref.handle, ref.grant.resolve_right (closed _)⟩

/-- A bound on actual changed bytes, independent of instruction order.
Deallocation and reuse during a call must also respect the bound. -/
def Writes (allowed : Address → Prop) (before after : Address → BitVec 8) : Prop :=
  ∀ x, after x ≠ before x → allowed x

variable {before after : Address → BitVec 8}

theorem Writes.frame (bound : Writes (Reaches P c heap loans i) before after)
    (word : WordAt heap a s) (closed : Private loans s.allocation)
    (foreign : i ≠ s.allocation.arena.inst) :
    ∀ k : Address, k < 8 → after (a+k) = before (a+k) := by
  intro k hk
  apply Classical.byContradiction
  intro changed
  exact foreign (word.exclusive closed hk (bound _ changed)).2

/-- Routines running as the owner may also have a restricted footprint.
A list of permitted allocations need not exclude the owner's whole arena. -/
def Within (heap : Bytes) (allows : Allocation → Prop) (x : Address) : Prop :=
  ∃ alloc k, heap x = some (alloc,k) ∧ allows alloc

theorem Writes.protect {allows : Allocation → Prop}
    (bound : Writes (Within heap allows) before after)
    (word : WordAt heap a s) (excluded : ¬ allows s.allocation) :
    ∀ k : Address, k < 8 → after (a+k) = before (a+k) := by
  intro k hk
  apply Classical.byContradiction
  intro changed
  obtain ⟨alloc, _, hit, ok⟩ := bound _ changed
  rw [word k hk] at hit
  cases (Prod.mk.inj (Option.some.inj hit)).1
  exact excluded ok

end HaleCore.Ownership
