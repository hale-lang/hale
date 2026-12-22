import Artifact
open HaleText

-- Trim exactly the runtime's four space bytes. ASCII case conversion
-- preserves UTF-8 bytes outside the ASCII alphabet.
example : applyAll [.trim,.lower] [9,65,195,137,90,32,13,10] =
    [97,195,137,122] := by decide +kernel
example : applyAll [.upper,.trim] [32,32,122,11] = [90,11] := by decide +kernel
example : applyAll [.trim] [32,9,10,13] = [] := by decide +kernel

private def borrowed : Flow := ⟨.borrowed,output+1,[.trim]⟩

example : (borrowed.call .clone [child,output+1]).isSome = false := by decide +kernel
example : (borrowed.call .clone [parent,input]).isSome = false := by decide +kernel
example : (borrowed.call .leave [child]).isSome = false := by decide +kernel
example : (borrowed.call (.transform .upper) [output+1]).isSome = false := by decide +kernel
example : ({borrowed with stage := .copied, value := output} : Flow).finish output = none :=
  by decide +kernel

example : targetCommand = some ⟨.line [32,32,84,69,83,84,32,32] [.trim,.lower]
    [116,101,115,116],[],0,0⟩ := command_checked

-- Even a route whose primitives all avoid d fails when its entry belongs to d.
example {m : HaleCore.Model} {s d : HaleCore.Group} {root : HaleCore.Fn}
    {route : List (Op × HaleCore.Fn)} (shared : root ∈ m.groupFns d) :
    ¬ safe (.forbidReaches s d ⟨true,true⟩ [] none) m root route :=
  fun h => h.2.1 shared
