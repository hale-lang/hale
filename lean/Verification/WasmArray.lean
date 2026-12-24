/- Array bodies use the same stack, calls, tests and event numbers
   as methods. Loads return i64 words, including unsigned extensions
   of low bytes. Stores write a full i64. i32 arithmetic
   on addresses can be lifted until the access: add, sub, xor and shl
   depend only on the low 32 bits. In this profile the memarg offset
   must be zero, so no nonwrapping displacement is lost. -/
namespace HaleWasm.Trace
open HaleTrace

private def arrayStep (b : Bytes) (stop : Nat) (targets : Calls) (s : Machine) :
    Option Next := do
  guard (s.pc < stop)
  let op := byte b s.pc
  let t := {s with pc := s.pc+1}
  if op == 0x0f then
    let [.word x] := s.stack | none
    return .ret x
  if op == 0x02 then
    guard (s.stack.isEmpty && byte b t.pc == 0x40)
    let dst ← afterBlock b (t.pc+1) stop 0 (stop-t.pc)
    return .go {t with pc := t.pc+1, labels := dst :: t.labels}
  if op == 0xa7 then
    let .word x :: rest := s.stack | none
    return .go {t with stack := .ptr x :: rest}
  if [0x6a,0x6b,0x73,0x74].contains op then
    let .ptr y :: .ptr x :: rest := s.stack | none
    let z ← match op with
      | 0x6a => some (Term.add x y)
      | 0x6b => some (Term.sub x y)
      | 0x73 => some (Term.bxor x y)
      | _ => do
        let .lit k := y | none
        pure (Term.shl x (k % 32))
    return .go {t with stack := .ptr z :: rest}
  if [0x54,0x56,0x58,0x5a].contains op then
    let .word y :: .word x :: rest := s.stack | none
    let c ← comparison (op-1) x.flipped y.flipped
    return .go {t with stack := c :: rest}
  if [0x83,0x84,0x85,0x86,0x88].contains op then
    let .word y :: .word x :: rest := s.stack | none
    let z ← match op with
      | 0x83 => some (Term.band x y)
      | 0x84 => some (Term.bor x y)
      | 0x85 => some (Term.bxor x y)
      | _ => do
        let .lit k := y | none
        pure (if op == 0x86 then Term.shl x (k % 64) else Term.shr x (k % 64))
    return .go {t with stack := .word z :: rest}
  if op == 0x31 || op == 0x33 || op == 0x35 then
    -- i64.load8_u, i64.load16_u and i64.load32_u. Emit the actual
    -- width so Meets reads just these bytes, even with aliased ports.
    let .ptr base :: rest := s.stack | none
    let (align,p) ← read b t.pc
    let (off,q) ← read b p
    let log := (op-0x31)/2
    guard (align ≤ log && off == 0)
    return .emit (.load base (2^log))
      {t with pc := q, site := s.site+1, stack := .word (.read s.site) :: rest}
  if op == 0x29 || op == 0x37 then
    guard ((← immediate b op t.pc).1 == 0)
  -- Never convert a lifted address into a word.
  guard ([0x00,0x01,0x0b,0x0c,0x0d,0x10,0x1a,0x1b,0x20,0x21,0x22,0x29,0x37,
          0x41,0x42,0x45,0x50,0x51,0x52,0x53,0x55,0x57,0x59,0x7c,0x7d,0x7e].contains op)
  step b stop targets s

-- A direct helper has its own locals and labels. Pass the actual
-- operands, keeping the caller's residual stack for the return.
-- Unlike a runtime service, the helper contributes its own events.
private def helper (m : Module) (targets : Calls) (s : Machine) :
    Option (Nat × Machine × Machine) := do
  let (f,q) ← read m.bytes (s.pc+1)
  guard (targets.lookup f).isNone
  let sig ← typed m f
  guard (sig.result == .word && sig.args.head? == some 127)
  let args := (s.stack.take sig.args.length).reverse
  guard (args.map Value.ty == sig.args)
  let body ← m.bodies[f - m.imported]?
  let frame ← start m.bytes body sig.args
  let locals := args ++ frame.locals.drop args.length
  return (body.hi, {frame with locals, site := s.site, result := .word},
    {s with pc := q, stack := s.stack.drop args.length})

private def arrayFollow (m : Module) (targets : Calls) :
    Nat → Nat → Machine → Option (Nat × Machine) → Tree
  | 0, _, s, _ => .stuck s.pc
  | fuel+1, stop, s, caller =>
    match arrayStep m.bytes stop targets s with
    | some (.ret v) =>
      match caller with
      | none => .ret v
      | some (hi,t) =>
        arrayFollow m targets fuel hi {t with site := s.site, stack := .word v :: t.stack} none
    | some .halt => .halt
    | some (.go t) => arrayFollow m targets fuel stop t caller
    | some (.emit ev t) => .step ev (arrayFollow m targets fuel stop t caller)
    | some (.fork c y n) =>
      .branch c (arrayFollow m targets fuel stop y caller) (arrayFollow m targets fuel stop n caller)
    | none =>
      if caller.isNone && s.pc < stop && byte m.bytes s.pc == 0x10 then
        match helper m targets s with
        | some (hi,t,cont) => arrayFollow m targets fuel hi t (some (stop,cont))
        | none => .stuck s.pc
      else .stuck s.pc
    | _ => .stuck s.pc

structure ArrayEntry where
  tree : Tree
  quiet : List Int
  bytes : Nat

def arrayEntry (b : Bytes) (name : List Nat) (widths : List (Option Nat)) : ArrayEntry :=
  let run : Option ArrayEntry := do
    let m ← openModule b
    let size ← memorySize b
    guard (size ≤ 2^32 && widths.length < 64)
    let f ← privateIndex b name
    let args := 127 :: widths.map fun n => if n.isSome then 127 else 126
    let body ← entryBody m f ([96,args.length] ++ args ++ [1,126])
    let frame ← start b body args
    let rt ← calls m [(symbol "lotus_arena_create_subregion",[127],true),
      (symbol "lotus_arena_destroy",[127],false),(symbol "lotus_set_caller_arena",[127],false)]
    -- One level of local calls with a shared allowance for inlined steps.
    let code := arrayFollow m rt (body.hi-body.lo+2048) body.hi {frame with result := .word} none
    return ⟨code,rt.map (fun r => Int.ofNat r.1),size⟩
  run.getD ⟨.stuck 0,[],0⟩

end HaleWasm.Trace
