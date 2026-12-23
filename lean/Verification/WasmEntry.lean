namespace HaleWasm
open HaleWord

private def initEntry (m : Module) (f : Nat) : Option Span := do
  let s ← entryBody m f [0x60,0,0]
  let (n,p) ← read m.bytes s.lo
  let q ← localsEnd m.bytes p n
  return ⟨q,s.hi⟩

-- An over-approximation of constructor stores from every traversed
-- branch and nested call. Memory-dependent proofs must account for
-- these writes even when the entry cost only needs the count.
private structure InitTrace where
  count : Nat
  writes : List Span := []

private def InitTrace.next (t : InitTrace) : InitTrace :=
  {t with count := t.count+1}

/-- The linker may insert constructors before a command export. Check
    every path of their finite, void-only call tree. Stack flags mark
    known zero addresses. Only in-bounds accesses at constant offsets
    are admitted. Blocks have no inputs or results, and br_if can only
    skip to the end of such a block with an empty residual stack. -/
private def initCode (m : Module) (size p stop : Nat) (stack : List Bool) : Nat → Option InitTrace
  | 0 => none
  | fuel + 1 => do
    let b := m.bytes
    guard (p < stop)
    let op := byte b p
    if p+1 == stop then
      guard (op == 0x0b && stack.isEmpty)
      return {count := 1}
    else if op == 0x10 then
      guard stack.isEmpty
      let (f,q) ← read b (p+1)
      let callee ← initEntry m f
      let inner ← initCode m size callee.lo callee.hi [] fuel
      let tail ← initCode m size q stop [] fuel
      return ⟨1+inner.count+tail.count,inner.writes ++ tail.writes⟩
    else if op == 0x02 || op == 0x0d then
      if op == 0x02 then guard (byte b (p+1) == 0x40 && stack.isEmpty)
      else guard (byte b (p+1) == 0 && stack.length == 1)
      return (← initCode m size (p+2) stop [] fuel).next
    else if op == 0x0b then
      guard stack.isEmpty
      return (← initCode m size (p+1) stop [] fuel).next
    else if op == 0x20 || op == 0x41 || op == 0x22 || op == 0x21 then
      let (v,q) ← read b (p+1)
      if op == 0x22 then return (← initCode m size q stop stack fuel).next
      else if op == 0x21 then return (← initCode m size q stop stack.tail fuel).next
      else return (← initCode m size q stop ((op == 0x41 && v == 0) :: stack) fuel).next
    else if op == 0x4b || op == 0x6a || op == 0xad then
      let n := if op == 0xad then 1 else 2
      guard (stack.length >= n)
      return (← initCode m size (p+1) stop (false :: stack.drop n) fuel).next
    else if [0x28,0x2d,0x36,0x37,0x3a].contains op then
      let load := op == 0x28 || op == 0x2d
      let (align,q) ← read b (p+1)
      let (off,r) ← read b q
      let width := if op == 0x37 then 8 else if op == 0x2d || op == 0x3a then 1 else 4
      guard (align <= 3 && off + width <= size)
      guard (stack[if load then 0 else 1]? == some true)
      let tail ← initCode m size r stop (if load then false :: stack.tail else stack.drop 2) fuel
      if load then return tail.next
      return {tail.next with writes := ⟨off,off+width⟩ :: tail.writes}
    else none

private def signedCmp : Nat → Option Cmp
  | 0x51 => some .eq | 0x52 => some .ne | 0x53 => some .lt
  | 0x55 => some .gt | 0x57 => some .le | 0x59 => some .ge
  | _ => none

-- The hidden argument never denotes a word. Keeping the origins of
-- pointers distinct also rules out releasing the parent or passing a
-- zero-initialized local in place of a live arena.
private inductive Slot where
  | parent
  | child
  | zero
  | word (e : Expr)
  | test (cmp : Cmp) (x y : Expr)
  | field (span : HaleMemory.Span)

private def Slot.i32 : Slot → Bool
  | .word _ | .field _ => false
  | _ => true

private structure Activation where
  pc : Nat
  stop : Nat
  locals : List Slot
  stack : List Slot := []

private def activate (b : Bytes) (body : Span) (args : List Slot) : Option Activation := do
  let (groups,q) ← read b body.lo
  guard (groups ≤ 64)
  let mut p := q
  let mut locals := args
  for _ in [0:groups] do
    let (count,r) ← read b p
    let ty := byte b r
    guard (ty == 0x7f || ty == 0x7e)
    guard (locals.length + count ≤ args.length + 64)
    locals := locals ++ List.replicate count (if ty == 0x7f then .zero else .word (.lit 0))
    p := r+1
  guard (p < body.hi)
  return ⟨p,body.hi,locals,[]⟩

-- The caller retains its locals and residual stack. The callee gets
-- exactly the operands its function type consumes, in parameter order.
private def enterWord (m : Module) (f : Nat) (s : Activation) :
    Option (Activation × Activation) := do
  let p ← definedType m f
  let (count,q) ← read m.bytes (p+1)
  guard (count ≤ s.stack.length && count ≤ 33)
  let hidden := count > 0 && byte m.bytes q == 0x7f
  let arity := if hidden then count-1 else count
  guard (arity ≤ 32)
  let sig := [0x60,count] ++ (if hidden then [0x7f] else []) ++
    List.replicate arity 0x7e ++ [1,0x7e]
  let body ← entryBody m f sig
  let args := (s.stack.take count).reverse
  let words ← if hidden then do
    let .parent :: xs := args | none
    pure xs
  else pure args
  guard (words.all fun v => match v with | .word _ => true | _ => false)
  return (← activate m.bytes body args, {s with stack := s.stack.drop count})

private def localOp (b : Bytes) (op : Nat) (s : Activation) : Option Activation := do
  let (i,q) ← read b (s.pc+1)
  let old ← s.locals[i]?
  if op == 0x20 then return {s with pc := q, stack := old :: s.stack}
  let v :: rest := s.stack | none
  guard (v.i32 == old.i32)
  return {s with pc := q, stack := (if op == 0x21 then rest else s.stack), locals := s.locals.set i v}

-- Keep large negative coefficients small in the word identities
-- supplied to the arithmetic prover. This changes neither the single
-- i64.mul instruction in the trace nor the wrapping product.
private def product (x y : Expr) : Expr :=
  match y with
  | .lit k => if k.msb then .sub (.lit 0) (.mul x (.lit (-k))) else .mul x y
  | _ => .mul x y

private theorem product_eval (args : List HaleWord.W) (x y : Expr) :
    (product x y).eval args = (Expr.mul x y).eval args := by
  unfold product
  split
  · split
    · simp only [Expr.eval]
      cases x.eval args <;> simp [BitVec.mul_neg]
    · rfl
  · rfl

private def wordOp (b : Bytes) (op : Nat) (s : Activation) : Option Activation := do
  if [0x20,0x21,0x22].contains op then return ← localOp b op s
  let p := s.pc+1
  if op == 0x01 then return {s with pc := p}
  if op == 0x1a then
    let _ :: rest := s.stack | none
    return {s with pc := p, stack := rest}
  if op == 0x42 then
    let (v,q) ← leb b p 10
    let n := BitVec.ofNat 64 v
    let x := if byte b (q-1) >= 64 then n - BitVec.ofNat 64 (2^(7*(q-p))) else n
    return {s with pc := q, stack := .word (.lit x) :: s.stack}
  if op == 0x1b then
    let .test c x y :: .word no :: .word yes :: rest := s.stack | none
    return {s with pc := p, stack := .word (.pick c x y yes no) :: rest}
  let .word y :: .word x :: xs := s.stack | none
  if let some cmp := signedCmp op then
    return {s with pc := p, stack := .test cmp x y :: xs}
  let z ← match op with
    | 0x7c => some (Expr.add x y)
    | 0x7d => some (Expr.sub x y)
    | 0x7e => some (product x y)
    | 0x83 => some (Expr.band x y)
    | 0x88 => do
      let .lit shift := y | none
      pure (Expr.shr x (shift.toNat % 64))
    | 0x86 => do
      let .lit shift := y | none
      pure (Expr.mul x (.lit (BitVec.ofNat 64 (2 ^ (shift.toNat % 64)))))
    | _ => none
  return {s with pc := p, stack := .word z :: xs}

private inductive Scope where
  | plain
  | ready (create release : Nat)
  | live (release : Nat)
  | closed

-- One fuel account and one trace for the entire call tree, including
-- each call and each end. A recursive or over-budget path fails closed.
private def wordExecution (m : Module) (s : Activation) (callers : List Activation)
    (scope : Scope) (trace : List Nat) : Nat → Option (Entry × List (Nat × Slot))
  | 0 => none
  | fuel+1 => do
    guard (s.pc < s.stop)
    let op := byte m.bytes s.pc
    let path := s.pc :: trace
    if op == 0x0b then
      guard (s.pc+1 == s.stop)
      let [.word x] := s.stack | none
      match callers with
      | [] =>
        match scope with
        | .plain | .closed => return (⟨x,path.reverse,0⟩,[])
        | _ => none
      | caller :: rest =>
        wordExecution m {caller with stack := .word x :: caller.stack} rest scope path fuel
    else if op == 0x10 then
      let (f,q) ← read m.bytes (s.pc+1)
      if let .ready create release := scope then
        if f == create then
          let .parent :: xs := s.stack | none
          let (entry,calls) ← wordExecution m {s with pc := q, stack := .child :: xs}
            callers (.live release) path fuel
          return (entry, (f, .parent) :: calls)
      if let .live release := scope then
        if f == release then
          let .child :: xs := s.stack | none
          let (entry,calls) ← wordExecution m {s with pc := q, stack := xs} callers .closed path fuel
          return (entry, (f, .child) :: calls)
      let (callee,caller) ← enterWord m f {s with pc := q}
      wordExecution m callee (caller :: callers) scope path fuel
    else
      wordExecution m (← wordOp m.bytes op s) callers scope path fuel

private def wordCode (m : Module) (s : Activation) (callers : List Activation)
    (scope : Scope) (trace : List Nat) (fuel : Nat) : Option Entry :=
  (wordExecution m s callers scope trace fuel).map Prod.fst

private def inputs (n : Nat) : List Slot :=
  (List.range n).map fun i => .word (.input i)

private def namedBody (b : Bytes) (name : List Nat) (arity : Nat) (returnsWord : Bool) :
    Option Span := do
  let m ← openModule b
  guard (arity ≤ 32)
  let f ← privateIndex b name
  let sig := [0x60,arity+1,0x7f] ++ List.replicate arity 0x7e ++
    (if returnsWord then [1,0x7e] else [0])
  entryBody m f sig

/-- Every direct call is to a defined body. An i32 hidden parameter
    must receive the entry's parent, which cannot enter arithmetic. -/
def internal (b : Bytes) (name : List Nat) (arity : Nat) : Option Entry := do
  let m ← openModule b
  let s ← namedBody b name arity true
  let frame ← activate b s (.parent :: inputs arity)
  wordCode m frame [] .plain [] 4096

/-- Host callers supply words only. A leading void constructor tree
    executes before the straight-line computation and has its own
    public cost bound. A direct call returning a word is ordinary code. -/
def exported (b : Bytes) (name : List Nat) (arity : Nat) : Option Entry := do
  let m ← openModule b
  let e ← findSection b 7 8 64
  let (exports,q) ← read b e.lo
  let start ← findExport b [95,104,97,108,101,95,115,116,97,114,116] q exports
  let _ ← entryBody m start [0x60,0,0]
  let f ← findExport b name q exports
  guard (arity ≤ 32)
  let sig := [0x60,arity] ++ List.replicate arity 0x7e ++ [1,0x7e]
  let frame ← activate b (← entryBody m f sig) (inputs arity)
  if byte b frame.pc == 0x10 then
    let (init,p) ← read b (frame.pc+1)
    if let some boot := initEntry m init then
      let trace ← initCode m (← memorySize b) boot.lo boot.hi [] 256
      let body ← wordCode m {frame with pc := p} [] .plain [] 4096
      return {body with startup := trace.count+1}
  wordCode m frame [] .plain [] 4096

private inductive Item where
  | receiver
  | word (x : Expr)

-- The only address on the stack is the unmodified receiver. Local
-- temporaries are words. No unmodeled pointer can enter a field access.
private def updateCode (block : Bool) (b : Bytes) (p stop : Nat) (locals : List Expr)
    (stack : List Item) (m : Cells) : Nat → Update
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let op := byte b p
    if op == 0x0b then
      guard (p+1 == stop && stack.isEmpty)
      return m.values
    if op == 0x20 then
      let (i,q) ← read b (p+1)
      let val ← if i == 0 then pure Item.receiver else pure (Item.word (← locals[i-1]?))
      updateCode block b q stop locals (val :: stack) m fuel
    else if op == 0x21 || op == 0x22 then
      let (i,q) ← read b (p+1)
      guard (i > 0 && i ≤ locals.length)
      let .word v :: rest := stack | none
      updateCode block b q stop (locals.set (i-1) v) (if op == 0x21 then rest else stack) m fuel
    else if op == 0x29 || op == 0x37 then
      let (align,q) ← read b (p+1)
      let (off,k) ← read b q
      guard (align ≤ 3)
      if op == 0x29 then
        let .receiver :: rest := stack | none
        updateCode block b k stop locals (.word (← m.load off) :: rest) m fuel
      else
        let .word v :: .receiver :: rest := stack | none
        updateCode block b k stop locals rest (← m.store off v) fuel
    else if op == 0x42 then
      let (v,q) ← leb b (p+1) 10
      let n := BitVec.ofNat 64 v
      let value := if byte b (q-1) >= 64 then n - BitVec.ofNat 64 (2^(7*(q-p-1))) else n
      updateCode block b q stop locals (.word (.lit value) :: stack) m fuel
    else
      let .word y :: .word x :: xs := stack | none
      if block && byte b (p+1) == 0x0d then
        -- A final, void block. br_if 0 skips the remainder of the
        -- block and returns. Fallthrough must also reach a balanced end.
        guard (byte b (p+2) == 0 && xs.isEmpty)
        let cmp ← signedCmp op
        let rest ← updateCode false b (p+3) stop locals [] m fuel
        guard (rest.length == m.values.length)
        return List.zipWith (Expr.pick cmp x y) m.values rest
      else if byte b (p+1) == 0x1b then
        let cmp ← signedCmp op
        let .word no :: .word yes :: rest := xs | none
        updateCode block b (p+2) stop locals (.word (.pick cmp x y yes no) :: rest) m fuel
      else
        let v ← match op with
          | 0x7c => pure (Expr.add x y)
          | 0x7d => pure (Expr.sub x y)
          | 0x7e => pure (Expr.mul x y)
          | _ => none
        updateCode block b (p+1) stop locals (.word v :: xs) m fuel

def update (b : Bytes) (name offs : List Nat) (arity : Nat) : Update := do
  let s ← namedBody b name arity false
  let (groups,p) ← read b s.lo
  let (n,start) ← if groups == 0 then pure (0,p) else do
    let (k,q) ← read b p
    guard (groups == 1 && k ≤ 64 && byte b q == 0x7e)
    pure (k,q+1)
  let args := (List.range arity).map fun i => Expr.input (offs.length+i)
  let block := byte b start == 0x02
  if block then guard (byte b (start+1) == 0x40 && byte b (s.hi-1) == 0x0b)
  updateCode block b (if block then start+2 else start) (if block then s.hi-1 else s.hi)
    (args ++ List.replicate n (.lit 0)) [] (← Cells.initial offs) (s.hi-start)

-- The caller-arena setter and its execution theorem are included only
-- for packages with state claims, from WasmSetter.lean.

-- Resolve the two external contracts once. The run must acquire a
-- child from the incoming parent and release that very child once.
private def regionRun (b : Bytes) (createName releaseName name : List Nat) (arity : Nat) :
    Option (Entry × List (Nat × Slot)) := do
  let m ← openModule b
  let s ← namedBody b name arity true
  let create ← privateIndex b createName
  let release ← privateIndex b releaseName
  let _ ← entryBody m create [0x60,1,0x7f,1,0x7f]
  let _ ← entryBody m release [0x60,1,0x7f,0]
  let frame ← activate b s (.parent :: inputs arity)
  wordExecution m frame [] (.ready create release) [] 4096

def region (b : Bytes) (createName releaseName name : List Nat) (arity : Nat) : Option Entry :=
  (regionRun b createName releaseName name arity).map Prod.fst

-- The field observation permits exactly one load through the incoming
-- receiver. Local moves preserve both the base and the returned span.
private def fieldCode (b : Bytes) (s : Activation) (loaded : Bool) :
    Nat → Option HaleMemory.Span
  | 0 => none
  | fuel+1 => do
    guard (s.pc < s.stop)
    let op := byte b s.pc
    if op == 0x0b then
      guard (s.pc+1 == s.stop)
      let [.field a] := s.stack | none
      return a
    if [0x20,0x21,0x22].contains op then
      return ← fieldCode b (← localOp b op s) loaded fuel
    guard (!loaded)
    let .parent :: rest := s.stack | none
    let logSize ← match op with
      | 0x29 => some 3 -- i64.load
      | 0x31 => some 0 -- i64.load8_u
      | 0x33 => some 1 -- i64.load16_u
      | 0x35 => some 2 -- i64.load32_u
      | _ => none
    let (align,p) ← read b (s.pc+1)
    let (off,q) ← read b p
    guard (align ≤ logSize)
    fieldCode b {s with pc := q, stack := .field ⟨off,2^logSize⟩ :: rest} true fuel

def unsignedField (b : Bytes) (name : List Nat) : Option HaleMemory.Span := do
  let s ← namedBody b name 0 true
  fieldCode b (← activate b s [.parent]) false (s.hi-s.lo)
end HaleWasm

namespace HaleWasm
private def expect (b : Bytes) (p : Nat) (bytes : List Nat) : Option Nat := do
  guard (matchesAt b p bytes)
  return p + bytes.length

private def nonnegative (b : Bytes) (p : Nat) : Option (Nat × Nat) := do
  let (v,q) ← read b p
  guard (byte b (q-1) < 64 && v < 2^31)
  return (v,q)

private def globalInit (b : Bytes) (p : Nat) : Nat → Option Nat
  | 0 => do
    guard (matchesAt b p [0x7f,0,0x41])
    let (v,q) ← nonnegative b (p+3)
    guard (byte b q == 0x0b)
    return v
  | n+1 => do
    guard (byte b p == 0x7f && byte b (p+2) == 0x41)
    let (_,q) ← read b (p+3)
    guard (byte b q == 0x0b)
    globalInit b (q+1) n

private def baseGlobal (b : Bytes) (i : Nat) : Option Nat := do
  let s ← findSection b 6 8 64
  let (n,p) ← read b s.lo
  guard (i < n)
  globalInit b p i

private def literalData (b : Bytes) (addr : Nat) (name : List Nat) : Option Unit := do
  let d ← findSection b 11 8 64
  let (n,p) ← read b d.lo
  let mut cursor := p
  let mut found := false
  for _ in [0:n] do
    guard (matchesAt b cursor [0,0x41])
    let (start,q) ← nonnegative b (cursor+2)
    guard (byte b q == 0x0b)
    let s ← sized b (q+1)
    cursor := s.hi
    let stop := start + (s.hi-s.lo)
    if start < addr + name.length && addr < stop then
      guard (!found && start ≤ addr && addr+name.length ≤ stop)
      guard (matchesAt b (s.lo+(addr-start)) name)
      found := true
  guard (cursor == d.hi && found)

end HaleWasm
namespace HaleWasm
-- The loader supplies (0,0), but the forwarding proof keeps the
-- parameters distinct. A literal zero cannot stand for either one.
private inductive Forward where
  | argc | argv | zero | result
  deriving BEq

private structure WrapperFrame where
  locals : List Forward
  stack : List Forward := []
  boot : Option InitTrace := none
  command : Option Span := none

-- Both command frames have two i32 parameters. Each group of
-- additional integer locals is initialized to zero on entry.
private def commandLocals (b : Bytes) (body : Span) (wrapper : Bool) :
    Option (Nat × Nat) := do
  let (groups,q) ← read b body.lo
  guard (groups ≤ 64)
  let mut p := q
  let mut n := 0
  for _ in [0:groups] do
    let (count,r) ← read b p
    let ty := byte b r
    guard (ty == 127 || (!wrapper && ty == 126))
    n := n+count
    guard (n ≤ 64)
    p := r+1
  guard (p < body.hi)
  return (n,p)

-- Enter the constructor tree and the command once each. Only moves
-- and drops can intervene, so the wrapper cannot alter memory, perform
-- another service or substitute a different status for the return.
private def forward (m : Module) (size p stop : Nat) (s : WrapperFrame) :
    Nat → Option (InitTrace × Span)
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let op := byte m.bytes p
    if op == 0x0b then
      guard (p+1 == stop && s.stack == [.result])
      return (← s.boot, ← s.command)
    if op == 0x01 then return ← forward m size (p+1) stop s fuel
    if op == 0x1a then
      let _ :: xs := s.stack | none
      return ← forward m size (p+1) stop {s with stack := xs} fuel
    let (i,q) ← read m.bytes (p+1)
    if op == 0x10 then
      if s.boot.isNone then
        let init ← initEntry m i
        let boot ← initCode m size init.lo init.hi [] 256
        return ← forward m size q stop {s with boot := some boot} fuel
      guard s.command.isNone
      let .argv :: .argc :: rest := s.stack | none
      let body ← entryBody m i [96,2,127,127,1,127]
      forward m size q stop {s with command := some body, stack := .result :: rest} fuel
    else
      let v ← s.locals[i]?
      if op == 0x20 then
        return ← forward m size q stop {s with stack := v :: s.stack} fuel
      guard (op == 0x21 || op == 0x22)
      let x :: rest := s.stack | none
      let stack := if op == 0x21 then rest else s.stack
      forward m size q stop {s with locals := s.locals.set i x, stack} fuel

private def forwarded (m : Module) : Option (InitTrace × Span) := do
  let b := m.bytes
  let sig := [96,2,127,127,1,127]
  let e ← findSection b 7 8 64
  let (count,start) ← read b e.lo
  -- The host invokes main on a fresh instance. An exported _hale_start
  -- is inert until called, unlike a start section.
  guard (findSection b 8 8 64).isNone
  let entry ← findExport b [109,97,105,110] start count
  let wrapper ← entryBody m entry sig
  let size ← memorySize b
  let (count,p) ← commandLocals b wrapper true
  let args := Forward.argc :: Forward.argv :: List.replicate count Forward.zero
  forward m size p wrapper.hi {locals := args} 256
end HaleWasm
