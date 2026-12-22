open HaleWasm.Allocator

deriving instance DecidableEq for HaleWasm.Bytes
deriving instance DecidableEq for HaleWasm.Allocator.Body

set_option maxRecDepth 8192 in
set_option maxHeartbeats 6000000 in
theorem wasm_allocator_binding : project linkedWasm = some candidate := by
  decide +kernel

set_option maxRecDepth 8192 in
set_option maxHeartbeats 6000000 in
theorem wasm_allocator : checked linkedWasm := by
  refine ⟨candidate, wasm_allocator_binding, ?_⟩
  intro i
  conv => arg 2; arg 2; cbv
  simp [Trace.run, Term.eval, protocol] <;> grind
