import Runtime
open HaleSession

-- Histories are newest first. A retry was submitted while worker 3
-- owned the receiver. Its first acquisition attempt had no effect.
private def attempt := [Action.enter 4, .submit, .publish 3, .enter 3, .submit]
private def retry := [Action.publish 4, .enter 4, .loseAck, .store 3] ++ attempt

example : (schedule ⟨19⟩ attempt).1.phase = .published 3 := by decide +kernel
example : (schedule ⟨19⟩ attempt).1.pending = 1 := by decide +kernel
example : (schedule ⟨19⟩ attempt).1.seen = false := by decide +kernel
example : (schedule ⟨19⟩ attempt).1.visible.seen = true := by decide +kernel
example : (schedule ⟨19⟩ (.store 4 :: attempt)).1.phase = .published 3 := by decide +kernel
example : (schedule ⟨19⟩ retry).1.replies = [19] := by decide +kernel
example : (schedule ⟨19⟩ retry).1.acked = false := by decide +kernel
example : (schedule ⟨19⟩ (.acknowledge :: retry)).1.acked = true := by decide +kernel

-- Removing suppression from the specification admits two replies.
example : ¬ HaleHistory.once 19 ⟨false,false,true,19⟩ := by
  intro h
  have bad := (h [.deliver,.deliver]).1
  simp [HaleHistory.session,HaleHistory.react] at bad
