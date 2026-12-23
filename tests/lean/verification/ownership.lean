import Artifact
open HaleTrace
open HaleCore.Ownership

private def cfg : HaleCore.Config := { born := [(2, 1)], used := [2] }
private def arena := current cfg 2
private def blank : Mem := fun _ => 0
private def heaps : Bytes := fun a =>
  if a < 8 then some (⟨arena,1⟩, a.toNat)
  else if a < 16 then some (⟨arena,0⟩, a.toNat - 8)
  else none

-- A receiver at 8 points to the immediately preceding record.
private theorem layout : Layout cfg arena heaps 8 blank [⟨0,0⟩] where
  live := ⟨⟨1, by decide⟩, rfl⟩
  field := by simp [Cell.pointer]
  inner := by simp [Cell.member]
  pointers := by
    intro c hc
    obtain rfl := List.mem_singleton.mp hc
    change WordAt heaps 8 ⟨⟨arena,0⟩,0⟩
    intro k small
    have lo : ¬ (8 : W) + k < 8 := by bv_omega
    have hi : (8 : W) + k < 16 := by bv_omega
    have ix : ((8 : W) + k).toNat - 8 = k.toNat := by bv_omega
    rw [heaps, ite_eq_right lo, ite_eq_left hi, ix]
    simp
  members := by
    intro c hc
    obtain rfl := List.mem_singleton.mp hc
    change WordAt heaps 0 ⟨⟨arena,1⟩,0⟩
    intro k small
    rw [show (0 : W) + k = k by bv_omega, heaps, ite_eq_left small]
    simp

example : Sep 8 blank [⟨0,0⟩] := layout.separated

-- A pointer overlapping its own record by even one byte is impossible.
example (heap : Bytes) : ¬ Layout cfg arena heap 7 blank [⟨0,0⟩] := by
  intro h
  exact (by decide : ¬ apartW 0 7) (h.separated.fields ⟨0,0⟩ (by simp) ⟨0,0⟩ (by simp))

-- Modular addresses alias across the end of the address space.
example {a b : Slot} {heap : Bytes} (different : a ≠ b)
    (left : WordAt heap 0xffffffffffffffff a) (right : WordAt heap 0 b) : False :=
  (by decide : ¬ apartW 0xffffffffffffffff 0) (left.apart right different)

-- A write to the last byte cannot satisfy the call frame.
example : ¬ Frame arena heaps [⟨0,0⟩] blank (blank.write 7 1 1) := by
  intro frame
  exact (by decide +kernel : (blank.write 7 1 1).word 0 ≠ blank.word 0)
    (layout.keeps frame ⟨0,0⟩ (by simp)).2
