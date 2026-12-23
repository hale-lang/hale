namespace HaleWasm
open HaleCommand
open Trace (Role)

-- Symbols are resolved by the same module and signature checks as
-- the other runtime roles. Never infer a test result from a branch.
private structure TestCalls where
  passed : Option Nat
  count : Option Nat
  failed : Option Nat

private def testCalls (d : Driver) (rt : List (Int × Role)) : Option TestCalls := do
  let b := d.module.bytes
  let pass := privateIndex b (Trace.symbol "lotus_test_note_pass")
  let count := privateIndex b (Trace.symbol "lotus_test_passes")
  let fail := privateIndex b (Trace.symbol "lotus_test_note_fail")
  let mut ids := []
  for (f,result) in [(pass,false),(count,true),(fail,false)] do
    if let some id := f then
      guard (!ids.contains id && !(d.calls.any fun r => r.1 == id) && (rt.lookup (id : Int)).isNone)
      let ret := if result then [1,126] else [0]
      let body ← entryBody d.module id ([96,0] ++ ret)
      let (n,p) ← read b body.lo
      let q ← localsEnd b p n
      guard (q < body.hi && byte b q != 0)
      ids := id :: ids
  return ⟨pass,count,fail⟩

end HaleWasm
