/- Value semantics for structured control in ordinary private word
   functions. Every feasible arm must supply an expression. A join
   supplies no fixed trace and cannot witness a timing claim. -/
namespace HaleWasm
open HaleWord

-- Locate the continuation of an empty block, parsing immediates
-- even for instructions skipped by a taken branch.
private def afterBlock (b : Bytes) (p stop depth : Nat) : Nat → Option Nat
  | 0 => none
  | n+1 => do
    guard (p+1 < stop)
    let op := byte b p
    if op == 0x0b then
      if depth == 0 then return p+1
      return ← afterBlock b (p+1) stop (depth-1) n
    if op == 0x02 then
      guard (byte b (p+1) == 0x40)
      return ← afterBlock b (p+2) stop (depth+1) n
    let q ← if [0x0c,0x0d,0x10,0x20,0x21,0x22].contains op then do
        pure (← read b (p+1)).2
      else if op == 0x42 then do pure (← leb b (p+1) 10).2
      else do
        guard ((signedCmp op).isSome ||
          [0x01,0x1a,0x1b,0x7c,0x7d,0x7e,0x83,0x86].contains op)
        pure (p+1)
    afterBlock b q stop depth n

-- A label is the first instruction after the block. Every admitted
-- block starts and ends with an empty operand stack. Both arms keep
-- the current locals and resume with the appropriate label stack.
private def branches (m : Module) (s : Activation) (labels : List Nat)
    (callers : List (Activation × List Nat)) (splits : Nat) : Nat → Option Expr
  | 0 => none
  | fuel+1 => do
    guard (s.pc < s.stop)
    let b := m.bytes
    let op := byte b s.pc
    let p := s.pc+1
    if op == 0x0b then
      if let dst :: rest := labels then
        guard (p == dst && s.stack.isEmpty)
        return ← branches m {s with pc := p} rest callers splits fuel
      guard (p == s.stop)
      let [.word x] := s.stack | none
      match callers with
      | [] => return x
      | (caller,ls) :: rest =>
        branches m {caller with stack := .word x :: caller.stack} ls rest splits fuel
    else if op == 0x10 then
      let (f,q) ← read b p
      let (callee,caller) ← enterWord m f {s with pc := q}
      branches m callee [] ((caller,labels) :: callers) splits fuel
    else if op == 0x02 then
      guard (s.stack.isEmpty && byte b p == 0x40)
      let dst ← afterBlock b (p+1) s.stop 0 512
      branches m {s with pc := p+1} (dst :: labels) callers splits fuel
    else if op == 0x0c || op == 0x0d then
      let (k,q) ← read b p
      let dst ← labels[k]?
      let taken := {s with pc := dst, stack := []}
      let outer := labels.drop (k+1)
      if op == 0x0c then
        guard s.stack.isEmpty
        return ← branches m taken outer callers splits fuel
      guard (splits > 0)
      let [.test c a z] := s.stack | none
      let yes ← branches m taken outer callers (splits-1) fuel
      let no ← branches m {s with pc := q, stack := []} labels callers (splits-1) fuel
      return .pick c a z yes no
    else
      branches m (← wordOp b op s) labels callers splits fuel

def branchValue (b : Bytes) (name : List Nat) (arity : Nat) : Option Expr := do
  let m ← openModule b
  let body ← namedBody b name arity true
  let s ← activate b body (.parent :: inputs arity)
  branches m s [] [] 6 512

end HaleWasm
