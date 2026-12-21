namespace HaleWasm
open HaleText

private def textRun (b : Bytes) (endPC : Nat) (roles : List (Nat × Service)) :
    Nat → Nat → List Nat → List Nat → Flow → Option (List Op)
  | 0,_,_,_,_ => none
  | fuel+1,p,locals,stack,flow => do
    guard (p < endPC)
    let op := byte b p
    if op == 11 then
      let [v] := stack | none
      guard (p+1 == endPC)
      return ← flow.finish v
    let (k,q) ← read b (p+1)
    if op == 16 then
      let role ← roles.lookup k
      guard (role.arity ≤ stack.length)
      let (next,v) ← flow.call role (stack.take role.arity).reverse
      return ← textRun b endPC roles fuel q locals (v.toList ++ stack.drop role.arity) next
    guard (k < locals.length)
    if op == 32 then
      return ← textRun b endPC roles fuel q locals ((← locals[k]?)::stack) flow
    let v::rest := stack | none
    guard (op == 33 || op == 34)
    textRun b endPC roles fuel q (locals.set k v) (if op == 33 then rest else stack) flow

def textEntry (b : Bytes) (name : List Nat) (names : List (List Nat × Service)) :
    Option (List Op) := do
  let m ← openModule b
  let f ← privateIndex b name
  let s ← entryBody m f [0x60,2,127,127,1,127]
  let mut roles := []
  for (key,role) in names do
    if let some i := privateIndex b key then
      let args := List.replicate role.arity 127
      let result := if role == .set || role == .leave then [0] else [1,127]
      let span ← entryBody m i ([96,role.arity] ++ args ++ result)
      let (n,p) ← read b span.lo
      let q ← localsEnd b p n
      guard (q < span.hi && byte b q != 0)
      guard (i != f && !(roles.any fun r => r.1 == i))
      roles := (i,role) :: roles
  let (groups,p) ← read b s.lo
  guard (groups ≤ 1)
  let (n,start) ← if groups == 0 then pure (0,p) else do
    let (count,q) ← read b p
    guard (count ≤ 64 && byte b q == 127)
    pure (count,q+1)
  textRun b s.hi roles 256 start ([parent,input] ++ List.replicate n 0) [] {}

end HaleWasm
