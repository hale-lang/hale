/- Array bodies use the same stack, calls, tests and event numbers
   as methods. Only i64 words cross the memory boundary. i32 arithmetic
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
  if op == 0x29 || op == 0x37 then
    guard ((← immediate b op t.pc).1 == 0)
  -- Never observe a lifted address as a word or a narrower load.
  guard ([0x00,0x01,0x0b,0x0c,0x0d,0x10,0x1a,0x1b,0x20,0x21,0x22,0x29,0x37,
          0x41,0x42,0x45,0x50,0x51,0x52,0x53,0x55,0x57,0x59,0x7c,0x7d,0x7e].contains op)
  step b stop targets s

private def arrayFollow (b : Bytes) (stop : Nat) (targets : Calls) : Nat → Machine → Tree
  | 0, s => .stuck s.pc
  | fuel+1, s =>
    match arrayStep b stop targets s with
    | some (.ret v) => .ret v
    | some .halt => .halt
    | some (.go t) => arrayFollow b stop targets fuel t
    | some (.emit ev t) => .step ev (arrayFollow b stop targets fuel t)
    | some (.fork c y n) =>
      .branch c (arrayFollow b stop targets fuel y) (arrayFollow b stop targets fuel n)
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
    let code := arrayFollow b body.hi rt (body.hi-body.lo) {frame with result := .word}
    return ⟨code,rt.map (fun r => Int.ofNat r.1),size⟩
  run.getD ⟨.stuck 0,[],0⟩

end HaleWasm.Trace
