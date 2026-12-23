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
private theorem layout : Layout cfg arena heaps .eight 8 blank [.behind 0 0] where
  live := ⟨⟨1, by decide⟩, rfl⟩
  field := by simp [Cell.pointer, Cell.field]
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

example : Sep .eight 8 blank [.behind 0 0] := layout.separated (by decide)

-- A pointer overlapping its own record by even one byte is impossible.
example (heap : Bytes) : ¬ Layout cfg arena heap .eight 7 blank [.behind 0 0] := by
  intro h
  exact (by decide : ¬ apartW 0 7)
    ((h.separated (by decide)).fields (.behind 0 0) (by simp) (.behind 0 0) (by simp) 0 rfl)

-- Modular addresses alias across the end of the address space.
example {a b : Slot} {heap : Bytes} (different : a ≠ b)
    (left : WordAt heap 0xffffffffffffffff a) (right : WordAt heap 0 b) : False :=
  (by decide : ¬ apartW 0xffffffffffffffff 0) (left.apart right different)

-- A write to the last byte cannot satisfy the call frame.
example : ¬ Frame arena heaps [.behind 0 0] blank (blank.write 7 1 1) := by
  intro frame
  exact (by decide +kernel : (blank.write 7 1 1).word 0 ≠ blank.word 0)
    (layout.keeps frame (.behind 0 0) (by simp)).2

/-! A state word of the receiver beside a record. The receiver at 8 has
its pointer in its first word and a count in its second. -/

private def wider : Bytes := fun a =>
  if a < 8 then some (⟨arena,1⟩, a.toNat)
  else if a < 24 then some (⟨arena,0⟩, a.toNat - 8)
  else none
private def both : List Cell := [.direct 8, .behind 0 0]

private theorem inReceiver (base : W) (at_ : Nat) (lo : 8 ≤ base) (hi : base ≤ 16)
    (ix : base.toNat - 8 = 8 * at_) : WordAt wider base ⟨⟨arena,0⟩,at_⟩ := by
  intro k small
  have l : ¬ base + k < 8 := by bv_omega
  have h : base + k < 24 := by bv_omega
  have i : (base + k).toNat - 8 = 8 * at_ + k.toNat := by bv_omega
  rw [wider, ite_eq_right l, ite_eq_left h, i]

private theorem mixedLayout : Layout cfg arena wider .eight 8 blank both where
  live := ⟨⟨1, by decide⟩, rfl⟩
  field := by
    intro c hc
    simp only [both, List.mem_cons, List.mem_nil_iff, or_false] at hc
    rcases hc with rfl | rfl <;> decide
  inner := by simp [both, Cell.member]
  pointers := by
    intro c hc
    simp only [both, List.mem_cons, List.mem_nil_iff, or_false] at hc
    rcases hc with rfl | rfl
    · exact inReceiver 16 1 (by decide) (by decide) (by decide)
    · exact inReceiver 8 0 (by decide) (by decide) (by decide)
  members := by
    intro c hc
    simp only [both, List.mem_cons, List.mem_nil_iff, or_false] at hc
    rcases hc with rfl | rfl
    · exact inReceiver 16 1 (by decide) (by decide) (by decide)
    · change WordAt wider 0 ⟨⟨arena,1⟩,0⟩
      intro k small
      rw [show (0 : W) + k = k by bv_omega, wider, ite_eq_left small]
      simp

-- The count, the record's word and the pointer share no byte.
example : Sep .eight 8 blank both := mixedLayout.separated (by decide)
-- A state word that is also the pointer to a record in scope is not a
-- layout this covers, and the decision says so.
example : clear [.direct 0, .behind 0 0] = false := by decide
example : clear both = true := by decide
-- The layout gives separation at four-byte pointers as well: a
-- pointer has a whole slot to itself, so the narrower read stays in it.
example {cfg : HaleCore.Config} {r : Arena} {heap : Bytes} {receiver : W} {m : Mem}
    {scope : List Cell} (l : Layout cfg r heap .four receiver m scope) (ok : clear scope = true) :
    Sep .four receiver m scope := l.separated ok
example (a q : W) (far : apartW a q) : apartP .four a q := apartP_of_apart .four far
