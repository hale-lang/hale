import Artifact

open HaleWasm

example : status none = none := rfl
example : status (some ⟨.signed (2^64),[],0,0⟩) = none := by decide +kernel
example : status (some ⟨.line [] [] [],[],0,0⟩) = none := by decide +kernel
example : status (some ⟨.signed 7,[],0,1⟩) = some 1 := by decide +kernel
example : stdout (some ⟨.signed (2^64-3),[],0,0⟩) = "-3\n" := by decide +kernel
