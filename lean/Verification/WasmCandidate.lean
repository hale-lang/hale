-- Propose a small body for reduction. The package rechecks it against
-- the entire module in the kernel without running this program.
def main : IO Unit := do
  let some body := HaleWasm.Allocator.project linkedWasm
    | throw (IO.userError "no supported allocator pair in this module")
  IO.println s!"def candidate : HaleWasm.Allocator.Body := ⟨⟨{body.code.size},{body.code.data}⟩,{body.core}⟩"
