namespace HaleWasm.Trace
open HaleTrace

-- A record method has no private frame traffic. Reject either global
-- instruction, including on a path that terminates early. The shared
-- immediate reader advances past operands, including LEB constants.
private def localOnly (b : Bytes) (pc stop : Nat) : Nat → Bool
  | 0 => pc == stop
  | fuel+1 => Id.run do
    if pc ≥ stop then return pc == stop
    let op := byte b pc
    if op == 0x23 || op == 0x24 then return false
    let some (_,q) := immediate b op (pc+1) | return false
    return localOnly b q stop fuel

private def recordImpl (b : Bytes) (name : List Nat) (arity : Nat) :
    Option (Tree × List Int) := do
  let m ← openModule b
  let body ← namedBody b name arity false
  let targets ← calls m arenaCalls
  let initial ← start b body (127 :: List.replicate arity 126)
  guard (localOnly b initial.pc body.hi 512)
  return (follow b body.hi targets 512 initial, targets.map fun t => (t.1 : Int))

/-- Index zero is the receiver, followed by signed arguments. Missing
    symbols, type errors, and unsupported code cannot yield an update. -/
def record (b : Bytes) (name : List Nat) (arity : Nat) : Tree × List Int :=
  (recordImpl b name arity).getD (.stuck 0, [])

end HaleWasm.Trace
