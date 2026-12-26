/- Value semantics for structured control in ordinary private word
   functions. Every feasible arm must supply an expression. A join
   supplies no fixed trace and cannot witness a timing claim. -/
namespace HaleWasm
open HaleWord

-- Unsigned i64 order is signed order after flipping bit 63. An i32
-- data slot is zero extended; the arena handle is never such a slot.
private def order : Nat → Option Cmp
  | 0x54 | 0x49 => some .lt
  | 0x56 | 0x4b => some .gt
  | 0x58 | 0x4d => some .le
  | 0x5a | 0x4f => some .ge
  | _ => none

private def flipSign (x : Expr) : Expr :=
  .bxor x (.lit 0x8000000000000000)

private def narrowWord (x : Expr) : Expr := .band x (.lit 0xffffffff)

-- The six low bits of the count select the factors of the multiplier.
-- This stays in the wrapping word language used by the shared checker.
private def shiftWord (x count : Expr) : Expr :=
  (List.range 6).foldl (fun acc i =>
    .mul acc (.pick .eq (.band count (.lit (BitVec.twoPow 64 i))) (.lit 0)
      (.lit 1) (.lit (BitVec.twoPow 64 (2^i))))) x

private def scalarOp (b : Bytes) (op : Nat) (s : Activation) : Option Activation := do
  let p := s.pc+1
  if op == 0x41 then
    let (v,q) ← read b p
    let n := BitVec.ofNat 32 v
    let x := if byte b (q-1) >= 64 then n - BitVec.ofNat 32 (2^(7*(q-p))) else n
    return {s with pc := q, stack := .bits (.lit (x.zeroExtend 64)) :: s.stack}
  if op == 0x23 then
    let (i,q) ← read b p
    let x ← baseGlobal b i
    return {s with pc := q, stack := .bits (.lit (BitVec.ofNat 64 x)) :: s.stack}
  if op == 0xa7 then
    let .word x :: rest := s.stack | none
    return {s with pc := p, stack := .bits (narrowWord x) :: rest}
  if op == 0xad then
    let .bits x :: rest := s.stack | none
    return {s with pc := p, stack := .word x :: rest}
  if op == 0x50 then
    let .word x :: rest := s.stack | none
    return {s with pc := p, stack := .test .eq x (.lit 0) :: rest}
  if let .word y :: .word x :: rest := s.stack then
    if op >= 0x54 then
      if let some c := order op then
        return {s with pc := p, stack := .test c (flipSign x) (flipSign y) :: rest}
    if op == 0x86 then
      if let .lit _ := y then return ← wordOp b op s
      return {s with pc := p, stack := .word (shiftWord x y) :: rest}
  if let .bits y :: .bits x :: rest := s.stack then
    if op <= 0x4f then
      if let some c := order op then
        return {s with pc := p, stack := .test c x y :: rest}
    if [0x6a,0x6b,0x71,0x72,0x73,0x74,0x76].contains op then
      let z ← match op with
        | 0x6a => match x,y with
          | .lit a, .lit d => some (Expr.lit ((a+d) &&& 0xffffffff))
          | _,_ => some (narrowWord (.add x y))
        | 0x6b => some (narrowWord (.sub x y))
        | 0x71 => some (Expr.band x y)
        | 0x72 => some (Expr.bor x y)
        | 0x73 => some (Expr.bxor x y)
        | _ => do
          let .lit k := y | none
          pure (if op == 0x74 then narrowWord (.shl x (k.toNat % 32)) else .shr x (k.toNat % 32))
      return {s with pc := p, stack := .bits z :: rest}
  wordOp b op s


-- Natural alignment exponent for unsigned loads returning an i64.
-- The block scanner and the array executor must agree on these widths.
private def narrowLoadLog : Nat → Option Nat
  | 0x31 => some 0
  | 0x33 => some 1
  | 0x35 => some 2
  | _ => none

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
    let q ← if [0x0c,0x0d,0x10,0x20,0x21,0x22,0x23,0x41].contains op then do
        pure (← read b (p+1)).2
      else if op == 0x42 then do pure (← leb b (p+1) 10).2
      else if op == 0x29 || op == 0x37 || (narrowLoadLog op).isSome then do
        let (align,r) ← read b (p+1)
        guard (align ≤ (narrowLoadLog op).getD 3)
        pure (← read b r).2
      else do
        guard ((signedCmp op).isSome || (order op).isSome ||
          [0x01,0x0f,0x1a,0x1b,0x45,0x50,0x6a,0x6b,0x71,0x72,0x73,0x74,0x76,
           0x7c,0x7d,0x7e,0x83,0x84,0x85,0x86,0x88,0xa7,0xad].contains op)
        pure (p+1)
    afterBlock b q stop depth n

-- Only the value projection can request conditional runtime calls
-- and table reads. No new timing, isolation or host-freedom evidence
-- is supplied to callers of the ordinary branch reader.
private structure Path where
  load? : Option (Expr → Nat → Expr → Option Expr) := none
  reached : Expr := .lit 1
  depth : Nat := 0
  closing : Bool := false

private def Path.arm (ctx : Path) (c : Cmp) (a z : Expr) (taken : Bool) : Path :=
  if ctx.load?.isNone then ctx else
    {ctx with reached := if taken then .pick c a z ctx.reached (.lit 0)
                         else .pick c a z (.lit 0) ctx.reached}

-- Check identities and signatures at the call site. Only a fresh,
-- properly nested chain may be opened. No handle can be reused after
-- a close. The optional caller slot stores only the incoming parent.
private def runtimeStep (m : Module) (ctx : Path) (f : Nat) (s : Activation) :
    Option (Path × Activation) := do
  guard ctx.load?.isSome
  let a :: rest := s.stack | none
  let named := fun (name : String) => privateIndex m.bytes (name.toList.map Char.toNat) == some f
  if named "lotus_arena_create_subregion" then
    guard (!ctx.closing)
    let _ ← entryBody m f [0x60,1,0x7f,1,0x7f]
    match a with
    | .parent => guard (ctx.depth == 0)
    | .owned k => guard (ctx.depth == k)
    | _ => none
    return ({ctx with depth := ctx.depth+1}, {s with stack := .owned (ctx.depth+1) :: rest})
  let _ ← entryBody m f [0x60,1,0x7f,0]
  if named "lotus_arena_destroy" then
    let .owned k := a | none
    guard (k == ctx.depth && k > 0)
    return ({ctx with depth := k-1, closing := true}, {s with stack := rest})
  guard (ctx.depth > 0 && !ctx.closing && named "lotus_set_caller_arena")
  let .parent := a | none
  return (ctx, {s with stack := rest})


-- A label is the first instruction after the block. Every admitted
-- block starts and ends with an empty operand stack. Both arms keep
-- the current locals and resume with the appropriate label stack.
private def branches (m : Module) (ctx : Path) (s : Activation) (labels : List Nat)
    (callers : List (Activation × List Nat)) (splits : Nat) : Nat → Option Expr
  | 0 => none
  | fuel+1 => do
    guard (s.pc < s.stop)
    let b := m.bytes
    let op := byte b s.pc
    let p := s.pc+1
    if op == 0x0b || op == 0x0f then
      if let dst :: rest := (if op == 0x0f then [] else labels) then
        guard (p == dst && s.stack.isEmpty)
        return ← branches m ctx {s with pc := p} rest callers splits fuel
      guard (op == 0x0f || p == s.stop)
      let [.word x] := s.stack | none
      match callers with
      | [] => guard (ctx.depth == 0); return x
      | (caller,ls) :: rest =>
        branches m ctx {caller with stack := .word x :: caller.stack} ls rest splits fuel
    else if op == 0x10 then
      let (f,q) ← read b p
      if let some (callee,caller) := enterWord m f {s with pc := q} then
        -- A table helper is pure. Join its branches before resuming
        -- the caller, without giving it access to the caller's scopes.
        if ctx.load?.isSome then
          guard (splits > 0)
          let x ← branches m {ctx with depth := 0, closing := true} callee [] [] (splits-1) fuel
          return ← branches m ctx {caller with stack := .word x :: caller.stack}
            labels callers (splits-1) fuel
        return ← branches m ctx callee [] ((caller,labels) :: callers) splits fuel
      let (next,t) ← runtimeStep m ctx f {s with pc := q}
      branches m next t labels callers splits fuel
    else if op == 0x29 then
      let load ← ctx.load?
      let .bits addr :: rest := s.stack | none
      let (align,q) ← read b p
      guard (align ≤ 3)
      let (off,r) ← read b q
      let value ← load addr off ctx.reached
      branches m ctx {s with pc := r, stack := .word value :: rest}
        labels callers splits fuel
    else if op == 0x02 then
      guard (s.stack.isEmpty && byte b p == 0x40)
      let dst ← afterBlock b (p+1) s.stop 0 512
      branches m ctx {s with pc := p+1} (dst :: labels) callers splits fuel
    else if op == 0x0c || op == 0x0d then
      let (k,q) ← read b p
      let dst ← labels[k]?
      let taken := {s with pc := dst, stack := []}
      let outer := labels.drop (k+1)
      if op == 0x0c then
        guard s.stack.isEmpty
        return ← branches m ctx taken outer callers splits fuel
      guard (splits > 0)
      let [.test c a z] := s.stack | none
      let yes ← branches m (ctx.arm c a z true) taken outer callers (splits-1) fuel
      let no ← branches m (ctx.arm c a z false) {s with pc := q, stack := []} labels callers (splits-1) fuel
      return .pick c a z yes no
    else
      branches m ctx (← scalarOp b op s) labels callers splits fuel

def branchValue (b : Bytes) (name : List Nat) (arity : Nat) : Option Expr := do
  let m ← openModule b
  let body ← namedBody b name arity true
  let s ← activate b body (.parent :: inputs arity)
  branches m {} s [] [] 6 512

-- An i32 local can carry the receiver through any number of moves.
-- Only this provenance can address a cell. In particular an untouched
-- i32 local, a comparison and the arena of a free function cannot.
private def writes (b : Bytes) (s : Activation) (labels : List Nat) (m : Cells)
    (splits : Nat) : Nat → Update
  | 0 => none
  | fuel+1 => do
    guard (s.pc < s.stop)
    let op := byte b s.pc
    let p := s.pc+1
    if op == 0x0b then
      guard s.stack.isEmpty
      if let dst :: rest := labels then
        guard (p == dst)
        return ← writes b {s with pc := p} rest m splits fuel
      guard (p == s.stop)
      return m.values
    else if op == 0x02 then
      guard (s.stack.isEmpty && byte b p == 0x40)
      let dst ← afterBlock b (p+1) s.stop 0 (s.stop-p)
      writes b {s with pc := p+1} (dst :: labels) m splits fuel
    else if op == 0x0c || op == 0x0d then
      let (k,q) ← read b p
      let dst ← labels[k]?
      let taken := {s with pc := dst, stack := []}
      let outer := labels.drop (k+1)
      if op == 0x0c then
        guard s.stack.isEmpty
        return ← writes b taken outer m splits fuel
      guard (splits > 0)
      let [.test c x y] := s.stack | none
      let yes ← writes b taken outer m (splits-1) fuel
      let no ← writes b {s with pc := q, stack := []} labels m (splits-1) fuel
      guard (yes.length == no.length)
      return List.zipWith (Expr.pick c x y) yes no
    else if op == 0x29 || op == 0x37 then
      let (align,q) ← read b p
      let (off,k) ← read b q
      guard (align ≤ 3)
      if op == 0x29 then
        let .receiver :: rest := s.stack | none
        writes b {s with pc := k, stack := .word (← m.load off) :: rest} labels m splits fuel
      else
        let .word v :: .receiver :: rest := s.stack | none
        writes b {s with pc := k, stack := rest} labels (← m.store off v) splits fuel
    else
      writes b (← wordOp b op s) labels m splits fuel

/-- An ordinary void method starts with the receiver followed by its
    arguments. Both successors of a test run to the end of the method,
    including operations after a block and all reads of earlier writes. -/
def update (b : Bytes) (name offs : List Nat) (arity : Nat) : Update := do
  let body ← namedBody b name arity false
  let args := (List.range arity).map fun i => Slot.word (.input (offs.length+i))
  let initial ← activate b body (.receiver :: args)
  writes b initial [] (← Cells.initial offs) 6 (body.hi-body.lo)

end HaleWasm
