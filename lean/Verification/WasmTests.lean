namespace HaleWasm
open HaleCommand
open Trace (Storage Role)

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

-- Read an actual zero-terminated diagnostic argument from initialized
-- data. A second overlapping segment or any possible write rejects it.
private def Driver.message (d : Driver) (p : Nat) : Option (List Nat) := do
  let b := d.module.bytes
  let data ← findSection b 11 8 64
  let (n,start) ← read b data.lo
  let mut at_ := start
  for _ in [0:n] do
    guard (matchesAt b at_ [0,0x41])
    let (base,q) ← nonnegative b (at_+2)
    guard (byte b q == 0x0b)
    let region ← sized b (q+1)
    at_ := region.hi
    if base ≤ p && p < base + (region.hi-region.lo) then
      let first := region.lo + (p-base)
      let mut bytes := []
      for i in [first:min (first+1024) region.hi] do
        let v := byte b i
        if v == 0 then
          d.literal p (bytes.reverse ++ [0])
          return bytes.reverse
        bytes := v :: bytes
      failure
  failure

inductive Diagnostic where
  | message (bytes : List Nat)
  | expected (value : Nat)
  | actual (value : Nat)
  | earlier (count : Nat)
  deriving DecidableEq, Repr

private def diagnostic (d : Driver) (s : Frame) (fmt p : Nat) : Option Diagnostic := do
  guard (s.sp ≤ p && p%8 == 0 && p+8 ≤ d.top)
  let matchesFormat := fun (str : String) => (d.literal fmt (Trace.symbol str ++ [0])).isSome
  if matchesFormat "ASSERTION FAILED: %s\n" then
    let address ← HaleCommand.load p 4 s.world.memory
    return .message (← d.message address)
  let v ← HaleCommand.load p 8 s.world.memory
  guard (v < 2^64)
  if matchesFormat "  expected: %lld\n" then return .expected v
  if matchesFormat "  actual:   %lld\n" then return .actual v
  guard (matchesFormat "  (%lld earlier assertion(s) passed)\n")
  return .earlier v

private structure TestState where
  count : Nat := 0
  failed : Bool := false
  nested : Bool := false
  log : List Diagnostic := []

-- The nested scratch region used during reporting has a different
-- handle from the assertion's own region, root and queue.
private def innerTestArena := queue + 20000

end HaleWasm
