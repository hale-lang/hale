import Artifact
open HaleTrace

private def dest : Spec := ⟨0,16,8,10,11,[],[7],42,3⟩
private def attempt (r : W) : List Did :=
  [.load 8 1 0, .call 10 [0,7,32,8,0,3,0] [(32,8,42)] r, .call 11 [] [] 0]

-- The low four bytes are the status. High bits cannot turn an abort
-- into a return, and an abort cannot store, continue, or publish twice.
example : Stops ⟨42⟩ dest (attempt 0x100000000) :=
  run_aborts _ rfl (by decide +kernel)
example : accepts dest (attempt 0) .ret {} = false := by decide +kernel
example : accepts dest (attempt 1) .halt {} = false := by decide +kernel
example : accepts dest (attempt 0 ++ [.store 8 1 1]) .halt {} = false := by decide +kernel
example : accepts dest ((attempt 0).take 2 ++ attempt 0) .halt {} = false := by decide +kernel
example : ¬ Stops ⟨43⟩ dest (attempt 0) := fun h => (by decide : (42 : W) ≠ 43) h.1

private def worker : HaleSession.Machine := ⟨0,.held 2,false,[9],false⟩

example : HaleSession.Aborts ⟨42⟩ worker 2 HaleSession.noDelivery ⟨false,[42],[9]⟩ :=
  ⟨rfl, rfl, [], rfl, rfl⟩
example : ¬ HaleSession.Aborts ⟨42⟩ worker 2 HaleSession.noDelivery ⟨false,[42],[42,9]⟩ :=
  fun h => (by decide : ([42,9] : List W) ≠ [9]) h.no_reply.2.2
example : HaleSession.Aborts ⟨42⟩ worker 2 (fun _ _ => True) ⟨false,[42],[42,9]⟩ :=
  ⟨rfl, rfl, [42], trivial, rfl⟩
