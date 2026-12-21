import Artifact
open HaleArena

-- Two workers request 8 bytes from the same cursor. Worker 1 is
-- suspended between the other worker's read and store.
private def layout : Layout := ⟨64,40,8,16⟩
private def start : Chunk := ⟨1024,0,64⟩

example : Schedule layout (.mutex 88) start .idle
    [.enter 0,.read 0 8 8,.blocked 1,.store 0 1064,.leave 0,
     .enter 1,.read 1 8 8,.store 1 1072,.leave 1]
    [⟨1064,8⟩,⟨1072,8⟩] ⟨1024,16,64⟩ .idle := by
  apply Schedule.enter
  · trivial
  apply Schedule.read
  apply Schedule.blocked (off := 88)
  · rfl
  · simp
  apply Schedule.store (u := 8)
  · exact ⟨by decide,by decide,by decide,⟨3,by decide⟩,by decide⟩
  · decide
  apply Schedule.leave
  apply Schedule.enter
  · trivial
  apply Schedule.read
  apply Schedule.store (u := 16)
  · exact ⟨by decide,by decide,by decide,⟨3,by decide⟩,by decide⟩
  · decide
  exact .leave .stop

-- Only the snapshot owner can commit.
example (w : Nat) (h : Schedule layout (.mutex 88) start (.pending 0 start 8 8)
    [.store w 1064] [⟨1064,8⟩] ⟨1024,8,64⟩ (.stored 0)) : w = 0 := by
  cases h; rfl

example (last : Chunk) (phase : Phase) : ¬ Schedule layout .singleAgent start .idle
    [.enter 1] [] last phase := by
  intro h
  cases h with
  | enter admitted _ => exact (by simp [allowed] : ¬allowed .singleAgent 1) admitted

-- The second worker cannot reuse the earlier pointer after the cursor
-- has advanced, even if the new request is otherwise identical.
example (u : Nat) : bump layout {start with used := 8} 8 8 ≠ some (1064,u) := by
  rw [show bump layout {start with used := 8} 8 8 = some (1072,16) by decide]
  simp

example : decideGrowth layout ⟨true,64,64,0⟩ 8 8 = .fixed := by decide
example : decideGrowth layout ⟨false,64,64,127⟩ 8 8 = .overLimit := by decide
example : decideGrowth layout ⟨false,64,64,128⟩ 8 8 = .request 64 := by decide
example : decideGrowth layout ⟨false,64,64,0⟩ 72 8 = .request 80 := by decide
