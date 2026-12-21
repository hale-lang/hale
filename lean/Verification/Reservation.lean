-- The only open continuation is the same in-window exit for an
-- absent head and a full head. No instruction there is assumed to run.
set_option maxRecDepth 8192 in
set_option maxHeartbeats 4000000 in
theorem arena_exit : ∃ pc, (HaleMachine.decode decodedCore).exit = some pc ∧
    pc < decodedCore.length := by
  refine ⟨(HaleMachine.decode decodedCore).exit.getD 0, ?_⟩
  decide +kernel

set_option maxRecDepth 8192 in
set_option maxHeartbeats 4000000 in
theorem arena_fast_path : HaleMachine.checked decodedCore ⟨40,8,16⟩ := by
  intro mem ρ
  conv => lhs; arg 3; cbv
  conv => rhs; arg 2; cbv
  simp only [HaleMachine.Tree.run, HaleMachine.Test.holds, HaleMachine.Term.eval,
    HaleMachine.writes, HaleMachine.fast, HaleMachine.bumpW, HaleMachine.sizeW,
    HaleMachine.alignW, List.map]
  grind

theorem arena_reservation : HaleMachine.reserves decodedCore :=
  HaleMachine.reserves_checked arena_fast_path
