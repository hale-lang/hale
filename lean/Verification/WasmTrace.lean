/- Symbolic execution of Wasm32 receiver methods and word entries. Entry locals are
   numbered from zero in the shared environment. An event number names
   one load or call result on a path. Only a validated, ordinary
   single-memory module with defined accesses is in scope. -/
namespace HaleWasm.Trace
open HaleTrace

private inductive Result where
  | unit
  | ptr
  | word
  deriving DecidableEq

private structure Call where
  args : List Nat
  result : Result

private abbrev Calls := List (Nat × Call)

private def calls (m : Module) (names : List (List Nat × List Nat × Bool)) :
    Option Calls := do
  let mut targets : Calls := []
  for (name,args,result) in names do
    if let some f := privateIndex m.bytes name then
      let ty := [0x60,args.length] ++ args ++ (if result then [1,127] else [0])
      let _ ← entryBody m f ty
      guard (!(targets.any fun t => t.1 == f))
      targets := (f,⟨args,if result then .ptr else .unit⟩) :: targets
  return targets

private def symbol (s : String) := s.toList.map Char.toNat

private def arenaCalls : List (List Nat × List Nat × Bool) := [
  (symbol "lotus_arena_create_subregion", [127], true),
  (symbol "lotus_caller_arena_or_global", [], true),
  (symbol "lotus_arena_destroy", [127], false),
  (symbol "lotus_set_caller_arena", [127], false)]

private inductive Value where
  | ptr (v : Term)
  -- An arena is an opaque i32. It can move through locals and calls
  -- but cannot be an address, operand, condition or routine result.
  | arena (v : Term)
  | word (v : Term)
  | flag (test : Test) (invert : Bool)

private def Value.ty : Value → Nat
  | .word _ => 126
  | _ => 127

private def Value.term : Value → Option Term
  | .word t | .ptr t | .arena t => some t
  | .flag .. => none

private structure Machine where
  pc : Nat
  result : Result := .unit
  structural : Bool := false
  arenaCreate : Option Nat := none
  locals : List Value
  stack : List Value := []
  labels : List Nat := []
  site : Nat := 0
  sp : Int := 0
  frame : List (Int × Nat × Term) := []
  bytes : List Nat := []

private def start (b : Bytes) (body : Span) (args : List Nat) : Option Machine := do
  let (n,q) ← read b body.lo
  guard (n ≤ 64)
  let mut locals := args.zipIdx.map fun (ty,i) =>
    if ty == 126 then Value.word (.arg i) else .ptr (.arg i)
  let mut pc := q
  for _ in [0:n] do
    let (k,p) ← read b pc
    let ty := byte b p
    guard ((ty == 126 || ty == 127) && locals.length+k ≤ 128)
    locals := locals ++ List.replicate k (if ty == 126 then .word (.lit 0) else .ptr (.lit 0))
    pc := p+1
  return {pc,locals}

-- Read immediates the same way during execution and when finding
-- branch destinations. In particular, an 0x0b inside a LEB is data.
private def jumpTable (b : Bytes) (p : Nat) : Option (List Nat × Nat × Nat) := do
  let (n,q) ← read b p
  guard (n ≤ 64)
  let mut at_ := q
  let mut arms := []
  for _ in [0:n] do
    let (d,next) ← read b at_
    arms := d :: arms
    at_ := next
  let (last,next) ← read b at_
  return (arms.reverse,last,next)

private def memoryOperand (b : Bytes) (p maxAlign : Nat) : Option (Nat × Nat) := do
  let (align,q) ← read b p
  guard (align ≤ maxAlign)
  read b q

private def immediate (b : Bytes) (op p : Nat) : Option (Nat × Nat) := do
  if op == 0x0e then return (0,(← jumpTable b p).2.2)
  if [0x02,0x0c,0x0d,0x10,0x20,0x21,0x22,0x23,0x24].contains op then return ← read b p
  if op == 0x42 || op == 0x41 then
    let bits := if op == 0x42 then 64 else 32
    let (v,q) ← leb b p (if bits == 32 then 5 else 10)
    let sign := if byte b (q-1) < 64 then 0 else (2^(7*(q-p))) % (2^bits)
    return ((v+2^bits-sign) % (2^bits),q)
  if [0x28,0x29,0x36,0x37,0x2d,0x3a].contains op then
    let maxAlign := if op == 0x28 || op == 0x36 then 2 else if op == 0x2d || op == 0x3a then 0 else 3
    return ← memoryOperand b p maxAlign
  guard ([0x00,0x0f,0x47,0x45,0x6a,0x6b,0x01,0x0b,0x1a,0x1b,0x50,0x51,0x52,0x53,0x55,0x57,0x59,0x7c,0x7d,0x7e,0x86].contains op)
  return (0,p)

private def operand (structural : Bool) (b : Bytes) (op p : Nat) : Option (Nat × Nat) :=
  -- Most instructions are common to both profiles. In a kernel replay
  -- every enclosing block scans their operands again. Consult the
  -- structural extensions only when the ordinary decoder refuses.
  match immediate b op p with
  | some args => some args
  | none =>
    -- i64.load8_u and i64.load16_u use the same memory operand
    -- format but admit different alignment exponents.
    if structural && (op == 0x31 || op == 0x33) then memoryOperand b p (if op == 0x31 then 0 else 1)
    else if structural && [0x46,0x54,0x56,0x58,0x5a,0x81,0x82,0x83,0x84,0x85,0x88,0xa7,0xad].contains op then some (0,p)
    else none

private def blockEnd (structural : Bool) (b : Bytes) (pc stop depth : Nat) : Nat → Option Nat
  | 0 => none
  | fuel+1 => do
    guard (pc+1 < stop)
    let op := byte b pc
    let (a,q) ← operand structural b op (pc+1)
    if op == 0x0b && depth == 0 then return q
    if op == 2 then guard (a == 0x40)
    let d := if op == 2 then depth+1 else if op == 0x0b then depth-1 else depth
    blockEnd structural b q stop d fuel

-- Test represents equality or a signed order. Reverse the operands
-- for greater-than and use the complement branch for inequality.
private def comparison (op : Nat) (x y : Term) : Option Value :=
  match op with
  | 0x51 | 0x52 => some (.flag ⟨8,x,y,.eq⟩ (op == 0x52))
  | 0x53 => some (.flag ⟨8,x,y,.lt⟩ false)
  | 0x55 => some (.flag ⟨8,y,x,.lt⟩ false)
  | 0x57 => some (.flag ⟨8,x,y,.le⟩ false)
  | 0x59 => some (.flag ⟨8,y,x,.le⟩ false)
  | _ => none

private inductive Next where
  | go (s : Machine)
  | emit (ev : Event) (s : Machine)
  | fork (c : Test) (yes no : Machine)
  | table (index : Term) (arms : List Machine) (fallback : Machine)
  | ret (value : Term)
  | halt

private def asTest (s : Machine) : Value → Option (Test × Bool)
  | .flag c inv => some (c,inv)
  | .ptr t =>
    let width := match t with
      | .read i => if s.bytes.contains i then 1 else 4
      | _ => 4
    some (⟨width,t,.lit 0,.eq⟩,true)
  | _ => none

-- The frame is private. Pointer arithmetic here stays in a bounded
-- interval below the incoming stack pointer. The caller supplies the
-- corresponding headroom and a disjoint shadow stack.
private def address (base : Term) (k : Nat) (sub : Bool) : Option Term := do
  let d := if sub then -(k : Int) else (k : Int)
  match base with
  | .frame off =>
    guard (-4096 ≤ off+d && off+d ≤ 0)
    return .frame (off+d)
  | .image p => return .image ((p+d) % (2^32))
  | _ => none

private def jump (s : Machine) (d : Nat) : Option Machine := do
  let dst ← s.labels[d]?
  return {s with pc := dst, labels := s.labels.drop (d+1), stack := []}

-- Interior pointers use i32.add, including a displacement that wraps.
-- The sum of two zero-extended operands fits i64.
private def add32 (x y : Term) : Term :=
  let z := Term.add x y
  .pick 8 .lt z (.lit (2^32)) z (.sub z (.lit (2^32)))

-- Read direct structural calls from the linked function and type
-- sections. Imports, reference types and multiple results are refused.
private def typed (m : Module) (f : Nat) : Option Call := do
  guard (f ≥ m.imported && f - m.imported < m.bodies.length)
  let n ← nthIndex m.bytes m.indexStart (f-m.imported)
  guard (n < m.typeCount)
  let p ← typeAt m.bytes m.types n
  guard (byte m.bytes p == 0x60)
  let inputs ← sized m.bytes (p+1)
  guard (inputs.hi - inputs.lo ≤ 32)
  let args := (List.range (inputs.hi-inputs.lo)).map fun k => byte m.bytes (inputs.lo+k)
  guard (args.all fun t => t == 127 || t == 126)
  let results ← sized m.bytes inputs.hi
  if results.hi == results.lo then return ⟨args,.unit⟩
  guard (results.hi == results.lo+1)
  let ty := byte m.bytes results.lo
  guard (ty == 127 || ty == 126)
  return ⟨args,if ty == 126 then .word else .ptr⟩

private def step (b : Bytes) (stop : Nat) (targets : Calls) (s : Machine) : Option Next := do
  guard (s.pc < stop)
  let op := byte b s.pc
  -- Structural functions and receiver methods have no private frame.
  if s.structural || s.result != .unit then guard (op != 0x23 && op != 0x24)
  let (a,q) ← operand s.structural b op (s.pc+1)
  let t := {s with pc := q}
  if op == 0x00 then return .halt
  -- Branch tables target enclosing empty blocks. The selector is
  -- consumed once, and out-of-range indices take the default edge.
  if s.structural && op == 0x0e then
    let [.ptr index] := s.stack | none
    let (arms,last,_) ← jumpTable b (s.pc+1)
    return .table index (← arms.mapM (jump s)) (← jump s last)
  if s.structural && op == 0x0f then
    match s.result, s.stack with
    | .word, [.word v] | .ptr, [.ptr v] => return .ret v
    | .unit, [] => return .ret (.lit 0)
    | _, _ => none
  if op == 0x01 then return .go t
  if op == 0x0b then
    if s.labels.isEmpty then
      guard (q == stop && s.sp == 0)
      match s.result, s.stack with
      | .word, [.word v] | .ptr, [.ptr v] => return .ret v
      | .unit, [] => return .ret (.lit 0)
      | _, _ => none
    guard s.stack.isEmpty
    guard (s.labels.head? == some q)
    return .go {t with labels := s.labels.tail}
  if op == 2 then
    guard (a == 0x40 && s.stack.isEmpty)
    let dst ← blockEnd s.structural b q stop 0 (stop-q)
    return .go {t with labels := dst :: s.labels}
  if op == 0x0c || op == 0x0d then
    let taken ← jump s a
    if op == 0x0c then
      guard s.stack.isEmpty
      return .go taken
    let [v] := s.stack | none
    let (c,inv) ← asTest s v
    let cont := {t with stack := []}
    return if inv then .fork c cont taken else .fork c taken cont
  if op == 0x10 then
    let k ← if s.structural then typed (← openModule b) a else targets.lookup a
    let args := (s.stack.take k.args.length).reverse
    guard (args.map Value.ty == k.args)
    let xs := s.stack.drop k.args.length
    let stack := match k.result with
      | .unit => xs
      | .ptr =>
        let v := Term.result s.site
        (if s.arenaCreate == some a then Value.arena v else .ptr v) :: xs
      | .word => .word (.result s.site) :: xs
    let ts ← args.mapM Value.term
    let exposed := ts.any fun v => match v with | .frame _ => true | _ => false
    let passed := if exposed then s.frame else []
    let frame := if exposed then [] else s.frame
    return .emit (.call a ts passed) {t with stack, frame, site := s.site+1}
  if op == 0x20 then return .go {t with stack := (← s.locals[a]?) :: s.stack}
  if op == 0x42 then return .go {t with stack := .word (.lit a) :: s.stack}
  if op == 0x41 then return .go {t with stack := .ptr (.lit a) :: s.stack}
  if op == 0x23 then
    let v ← if a == 0 then pure (Term.frame s.sp) else do
      pure (Term.image (← baseGlobal b a))
    return .go {t with stack := .ptr v :: s.stack}
  let y :: ys := s.stack | none
  if op == 0x24 then
    let .ptr (.frame sp) := y | none
    guard (a == 0 && sp%16 == 0)
    return .go {t with sp, stack := ys, frame := s.frame.filter (fun x => x.1 ≥ sp)}
  if op == 0x45 then
    let (c,inv) ← asTest s y
    return .go {t with stack := .flag c (!inv) :: ys}
  if s.structural && op == 0xad then
    let z ← match y with
      | .ptr x => some x.low32
      | .flag c inv =>
        let yes := Term.lit (if inv then 0 else 1)
        let no := Term.lit (if inv then 1 else 0)
        some (.pick c.bytes c.rel c.a c.b yes no)
      | _ => none
    return .go {t with stack := .word z :: ys}
  if s.structural && op == 0xa7 then
    let .word v := y | none
    return .go {t with stack := .ptr v.low32 :: ys}
  if s.structural && (op == 0x6a || op == 0x46 || op == 0x47 || op == 0x36) then
    let .ptr v := y | none
    let .ptr x :: tail := ys | none
    if op == 0x36 then return .emit (.store (x.offset a) 4 v) {t with site := s.site+1, stack := tail}
    if op == 0x46 || op == 0x47 then return .go {t with stack := .flag ⟨4,x,v,.eq⟩ (op == 0x47) :: tail}
    return .go {t with stack := .ptr (add32 x v) :: tail}
  if op == 0x6a || op == 0x6b then
    let .ptr (.lit k) := y | none
    let .ptr base :: tail := ys | none
    if op == 0x6a then
      match base with
      | .arg _ | .read _ => return .go {t with stack := .ptr (add32 base (.lit k)) :: tail}
      | _ => pure ()
    let v ← address base k (op == 0x6b)
    return .go {t with stack := .ptr v :: tail}
  if op == 0x3a then
    let .ptr (.lit v) := y | none
    let .ptr base :: xs := ys | none
    return .emit (.store (base.offset a) 1 (.lit (v%256))) {t with site := s.site+1, stack := xs}
  if op == 0x1a then return .go {t with stack := ys}
  if op == 0x21 || op == 0x22 then
    guard (y.ty == (← s.locals[a]?).ty)
    return .go {t with locals := s.locals.set a y, stack := if op == 0x21 then ys else s.stack}
  if op == 0x28 || op == 0x29 || op == 0x2d || op == 0x31 || op == 0x33 then
    let .ptr base := y | none
    if let .frame _ := base then none
    if op == 0x31 || op == 0x33 then
      let k := if op == 0x31 then 1 else 2
      return .emit (.load (base.offset a) k) {t with site := s.site+1, stack := .word (.read s.site) :: ys}
    if op == 0x2d then
      return .emit (.load (base.offset a) 1) {t with
        site := s.site+1, bytes := s.site :: s.bytes, stack := .ptr (.read s.site) :: ys}
    let v := if op == 0x28 then Value.ptr (.read s.site) else .word (.read s.site)
    return .emit (.load (base.offset a) (if op == 0x28 then 4 else 8))
      {t with site := s.site+1, stack := v :: ys}
  if op == 0x50 then
    let .word x := y | none
    return .go {t with stack := .flag ⟨8,x,.lit 0,.eq⟩ false :: ys}
  if op == 0x1b then
    let .flag c inv := y | none
    let .word no :: .word yes :: rest := ys | none
    let v := if inv then Term.pick c.bytes c.rel c.a c.b no yes else .pick c.bytes c.rel c.a c.b yes no
    return .go {t with stack := .word v :: rest}
  let .word v := y | none
  if op == 0x37 then
    let .ptr base :: rest := ys | none
    if let .frame off := base.offset a then
      guard (s.sp ≤ off && off+8 ≤ 0)
      let keep := s.frame.filter fun x => x.1+8 ≤ off || off+8 ≤ x.1
      return .go {t with stack := rest, frame := (off,8,v) :: keep}
    return .emit (.store (base.offset a) 8 v) {t with site := s.site+1, stack := rest}
  let .word u :: rest := ys | none
  -- As in the native command reader, negative indices name internal
  -- arithmetic. A Wasm call reads an unsigned function index.
  let variableShift := match v with
    | .lit _ => false
    | _ => op == 0x86 || op == 0x88
  if s.structural && (op == 0x81 || op == 0x82 || variableShift) then
    return .emit (.call (-(op : Int)) [u,v] [])
      {t with site := s.site+1, stack := .word (.result s.site) :: rest}
  if s.structural && [0x54,0x56,0x58,0x5a,0x83,0x84,0x85,0x88].contains op then
    let z ← match op with
      | 0x54 | 0x56 | 0x58 | 0x5a => comparison (op-1) u.flipped v.flipped
      | 0x83 => some (Value.word (.band u v))
      | 0x84 => some (Value.word (.bor u v))
      | 0x85 => some (Value.word (.bxor u v))
      | _ => do
        let .lit n := v | none
        pure (Value.word (.shr u (n%64)))
    return .go {t with stack := z :: rest}
  let z ← match op with
    | 0x7c => some (Value.word (.add u v))
    | 0x7d => some (.word (.sub u v))
    | 0x7e => some (.word (.mul u v))
    | 0x86 => do
      let .lit n := v | none
      if s.structural then return .go {t with stack := .word (.mul u (.lit (2^(n%64)))) :: rest}
      guard (n%64 == 1)
      pure (Value.word (.add u u))
    | _ => comparison op u v
  return .go {t with stack := z :: rest}

private def follow (b : Bytes) (stop : Nat) (targets : Calls) : Nat → Machine → Tree
  | 0, s => .stuck s.pc
  | fuel+1, s =>
    match step b stop targets s with
    | none => .stuck s.pc
    | some (.ret v) => .ret v
    | some .halt => .halt
    | some (.go t) => follow b stop targets fuel t
    | some (.emit ev t) => .step ev (follow b stop targets fuel t)
    | some (.table v arms fallback) =>
      arms.zipIdx.foldr (fun (s,i) other =>
        .branch ⟨4,v,.lit i,.eq⟩ (follow b stop targets fuel s) other)
        (follow b stop targets fuel fallback)
    | some (.fork c y n) => .branch c (follow b stop targets fuel y) (follow b stop targets fuel n)

def structuralBody (b : Bytes) (f : Nat) (arenas : List Nat) (create : Option Nat) :
    Option Tree := do
  let m ← openModule b
  let call ← typed m f
  let body ← m.bodies[f-m.imported]?
  let initial ← start b body call.args
  let locals := initial.locals.zipIdx.map fun (v,i) =>
    if arenas.contains i then Value.arena (.arg i) else v
  return follow b body.hi [] 512 {initial with
    result := call.result, structural := true, locals, arenaCreate := create}

end HaleWasm.Trace
