import Artifact
namespace HaleWasm.Heap

-- A wrapper before the child and a payload after it may be written
-- without changing the child. Crossing either boundary by one byte
-- invalidates a complete field read, even with a zero store.
private def stored : Trace.Storage :=
  { blocks := [⟨32,48,16⟩], next := 80,
    world := ({} : HaleCommand.World).write 48 8 0 }

private def put (s : Trace.Storage) (p n : Nat) :=
  {s with world := s.world.write p n 0}

example : Outside 48 56 stored (put (put stored 44 4) 56 8) :=
  .write (.write .same (by decide)) (by decide)

private theorem crosses (p : Nat) (h : getField (put stored p 4) 48 8 = none) :
    ¬ Outside 48 56 stored (put stored p 4) := by
  intro frame
  have ok : getField stored 48 8 = some 0 := by decide +kernel
  have same := frame.keeps 48 8 0 (by decide) (by decide) (by decide) ok
  rw [h] at same
  contradiction

example : ¬ Outside 48 56 stored (put stored 45 4) := crosses 45 (by decide +kernel)
example : ¬ Outside 48 56 stored (put stored 55 4) := crosses 55 (by decide +kernel)

-- An allocation in a released arena cannot supply an input.
example : getField {stored with live := []} 48 8 = none := by decide +kernel

-- A child with an allocation immediately after the protected interval
-- may be popped. Reassigning the live data to that child loses it.
private def nested (owner : Nat) : Trace.Storage :=
  {stored with blocks := [⟨48,8,owner⟩,⟨56,8,32⟩], live := [32,16]}

example : Outside 48 56 (nested 16) {nested 16 with live := [16]} := by
  refine .release (a := 32) (q := 0) .same ?_ ?_
  · rfl
  · simp [Apart,nested]

example : ¬ Outside 48 56 (nested 32) {nested 32 with live := [16]} := by
  intro frame
  have ok : getField (nested 32) 48 8 = some 0 := by decide +kernel
  have same := frame.keeps 48 8 0 (by decide) (by decide) (by decide) ok
  contradiction

end HaleWasm.Heap
