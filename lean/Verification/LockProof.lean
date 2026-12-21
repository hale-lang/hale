set_option maxRecDepth 8192 in
set_option maxHeartbeats 4000000 in
theorem allocator_lock :
    HaleLock.checked lockABI wrapper (HaleLock.returnsNull lockABI wrapper) := by
  conv => arg 3; cbv
  intro mem ρ
  conv => arg 6; arg 3; cbv
  simp only [HaleLock.protocol, HaleLock.Trace.run, HaleLock.Event.eval,
    HaleMachine.Test.holds, HaleMachine.Term.eval]
  simp [wrapper, lockABI] <;> grind [HaleLock.sysV, HaleLock.darwin]
