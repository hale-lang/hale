import Artifact
open HaleTrace HaleCore.Ownership
open HaleWasm.Trace (Mapped CallsOutside)

-- Three adjacent pointers, including two in the same eight-byte slot.
-- One direct state word follows them. The high half of each pointer
-- load's containing word must never enter that pointer's value.
private def cfg : HaleCore.Config := { born := [(2, 1)], used := [2] }
private def arena := current cfg 2
private def memory : Mem := fun a =>
  if a == 20 then 40 else if a == 24 then 48 else if a == 28 then 56 else 0
private def objects : Bytes := fun a =>
  if a < 16 then none
  else if a < 40 then some (⟨arena,0⟩, a.toNat - 16)
  else if a < 48 then some (⟨arena,5⟩, a.toNat - 40)
  else if a < 56 then some (⟨arena,9⟩, a.toNat - 48)
  else if a < 64 then some (⟨arena,13⟩, a.toNat - 56)
  else none
private def cells : List Cell := [.behind 4 0,.behind 8 0,.behind 12 0,.direct 16]

private theorem layout : Mapped cfg arena objects 16 memory cells where
  live := ⟨⟨1, by decide⟩, rfl⟩
  fields := by
    intro c hc k hk
    simp [cells] at hc
    have small : k = 0 ∨ k = 1 ∨ k = 2 ∨ k = 3 ∨ k = 4 ∨ k = 5 ∨ k = 6 ∨ k = 7 := by bv_omega
    rcases hc with rfl|rfl|rfl|rfl <;>
      rcases small with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> decide +kernel
  links := by
    intro c hc f hf k hk
    simp [cells] at hc
    have small : k = 0 ∨ k = 1 ∨ k = 2 ∨ k = 3 := by bv_omega
    rcases hc with rfl|rfl|rfl|rfl <;> simp [Cell.through] at hf
    all_goals subst f; rcases small with rfl|rfl|rfl|rfl <;> decide +kernel

example : Sep .four 16 memory cells := layout.separated (by decide)

-- The last byte of the second pointer belongs to the receiver.
example : ¬ CallsOutside arena objects cells memory (memory.write 27 1 1) := by
  intro frame
  have kept := (layout.keeps frame (.behind 8 0) (by simp [cells])).1 8 rfl
  exact (by decide +kernel : (memory.write 27 1 1).pointer .four 24 ≠ memory.pointer .four 24) kept

example : HaleWasm.Trace.clear [.direct 8,.behind 12 0] = false := by decide
