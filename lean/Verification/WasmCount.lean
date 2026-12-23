namespace HaleWasm.Count
open HaleWord

-- Bind the result of an instruction outside the ordinary expression
-- fragment to the next word slot. Division requires a positive constant,
-- ruling out both traps before evaluating either side of a select.
private inductive Op where
  | div (den : W)
  | sign (amount : Nat)
  | xor (rhs : Expr)
  | greater (rhs : Expr)

private structure Binding where
  lhs : Expr
  op : Op

private def Binding.eval (xs : List W) (v : Binding) : Option W := do
  let x ← v.lhs.eval xs
  match v.op with
  | .div y => do
    guard (0 < y.toInt)
    return x.sdiv y
  | .sign n => return x.sshiftRight (n%64)
  | .xor rhs => return x ^^^ (← rhs.eval xs)
  | .greater rhs => return if (← rhs.eval xs) < x then 1 else 0

private def evaluate (xs : List W) (value : Expr) : List Binding → Option W
  | [] => value.eval xs
  | b :: bs => do evaluate (xs ++ [← b.eval xs]) value bs

private def extra (b : Bytes) (s : Activation) (index : Nat) :
    Option (Activation × Option Binding) := do
  let op := byte b s.pc
  let p := s.pc+1
  if op == 0x23 then
    let (g,q) ← read b p
    let addr ← baseGlobal b g
    return ({s with pc := q, stack := .bits (.lit (.ofNat 64 addr)) :: s.stack}, none)
  if op == 0x41 then
    let (n,q) ← nonnegative b p
    return ({s with pc := q, stack := .bits (.lit (.ofNat 64 n)) :: s.stack}, none)
  if op == 0x6a then
    let .bits (.lit y) :: .bits (.lit x) :: xs := s.stack | none
    return ({s with pc := p, stack := .bits (.lit ((x+y) &&& 0xffffffff)) :: xs}, none)
  if op == 0xa7 then
    let .word x :: xs := s.stack | none
    return ({s with pc := p, stack := .bits (.band x (.lit 0xffffffff)) :: xs}, none)
  if op == 0x71 then
    let .bits y :: .bits x :: xs := s.stack | none
    return ({s with pc := p, stack := .bits (.band x y) :: xs}, none)
  if op == 0x1b then
    if let .bits c :: xs := s.stack then
      return (← wordOp b op {s with stack := .test .ne c (.lit 0) :: xs}, none)
  if [0x7f,0x87,0x85,0x56].contains op then
    let .word y :: .word x :: xs := s.stack | none
    let v ← match op with
      | 0x7f => do
        let .lit den := y | none
        pure (Op.div den)
      | 0x87 => do
        let .lit shift := y | none
        pure (Op.sign shift.toNat)
      | 0x85 => pure (Op.xor y)
      | 0x56 => pure (Op.greater y)
      | _ => none
    let out := if op == 0x56 then Slot.test .ne (.input index) (.lit 0)
               else Slot.word (.input index)
    return ({s with pc := p, stack := out :: xs}, some ⟨x,v⟩)
  return (← wordOp b op s, none)

-- The linked caller loads a parent from a fixed address. Only a child
-- returned by the allocator can be released. The arithmetic operands
-- cannot alias either arena handle.
private inductive Arena where
  | initial
  | supplied
  | loaded (p : Nat)
  | created (p : Option Nat)
  | installed (p : Option Nat)
  | released (p : Option Nat)

private structure Runtime where
  create : Nat
  set : Option Nat
  release : Nat

private def runtime (m : Module) : Option Runtime := do
  let bind (name : String) (ret : Bool) := do
    let f ← privateIndex m.bytes (name.toList.map Char.toNat)
    let body ← entryBody m f ([0x60,1,127] ++ if ret then [1,127] else [0])
    let (n,p) ← read m.bytes body.lo
    let q ← localsEnd m.bytes p n
    guard (q < body.hi && byte m.bytes q != 0)
    pure f
  let create ← bind "lotus_arena_create_subregion" true
  let set := bind "lotus_set_caller_arena" false
  let release ← bind "lotus_arena_destroy" false
  guard (some create != set && create != release && set != some release)
  return ⟨create,set,release⟩

structure Code where
  arity : Nat
  value : Expr
  slots : List Binding
  parent : Option Nat

private def go (m : Module) (arity : Nat) (s : Activation) (callers : List Activation)
    (scope : Arena) (ops : List Binding) : Nat → Option Code
  | 0 => none
  | fuel+1 => do
    guard (s.pc < s.stop)
    let b := m.bytes
    let op := byte b s.pc
    if op == 0x0b then
      guard (s.pc+1 == s.stop)
      let [Slot.word x] := s.stack | none
      match callers with
      | [] =>
        match scope with
        | .released p => return ⟨arity,x,ops.reverse,p⟩
        | .initial | .supplied => return ⟨arity,x,ops.reverse,none⟩
        | _ => none
      | caller :: rest =>
        return ← go m arity {caller with stack := .word x :: caller.stack} rest scope ops fuel
    if op == 0x28 then
      let .initial := scope | none
      let .bits (.lit base) :: xs := s.stack | none
      let (align,q) ← read b (s.pc+1)
      let (offset,next) ← read b q
      let p := base.toNat + offset
      guard (align ≤ 2 && p+4 ≤ (← memorySize b))
      return ← go m arity {s with pc := next, stack := .parent :: xs} callers (.loaded p) ops fuel
    if op == 0x10 then
      let (f,q) ← read b (s.pc+1)
      let t := {s with pc := q}
      if let some rt := runtime m then
        if f == rt.create then
          let p ← match scope with
            | .loaded p => some (some p)
            | .supplied => some none
            | _ => none
          let .parent :: xs := s.stack | none
          return ← go m arity {t with stack := .child :: xs} callers (.created p) ops fuel
        if some f == rt.set then
          let .created p := scope | none
          let .parent :: xs := s.stack | none
          return ← go m arity {t with stack := xs} callers (.installed p) ops fuel
        if f == rt.release then
          let p ← match scope with
            | .created p | .installed p => some p
            | _ => none
          let .child :: xs := s.stack | none
          return ← go m arity {t with stack := xs} callers (.released p) ops fuel
      let (callee,caller) ← enterWord m f t
      return ← go m arity callee (caller :: callers) scope ops fuel
    let (t,result) ← extra b s (arity+ops.length)
    go m arity t callers scope (result.toList ++ ops) fuel

open HaleCommand

-- Replay the exported startup, including ordinary void forwarding calls.
-- The host has already supplied the environment. Service results remain
-- opaque handles, so integer arithmetic cannot forge the parent or queue.
private def startup (d : Driver) (slot pc stop : Nat) (s : Frame) :
    Nat → Option World
  | 0 => none
  | fuel+1 => do
    guard (pc < stop)
    let b := d.module.bytes
    let op := byte b pc
    if op == 11 then
      guard (pc+1 == stop && s.stack.isEmpty)
      return s.world
    let (a,q) ← decodeArg b op (pc+1)
    if op == 16 then
      if let some (_,k,_) := d.calls.find? (fun r => r.1 == a && r.2.1 != .print) then
        guard (k == .makeQueue || k == .setQueue || k == .create)
        if k == .create then guard ((← s.stack.head?) < d.top)
        return ← startup d slot q stop (← runtimeCall d s a) fuel
      let body ← entryBody d.module a [96,0,0]
      let (n,p) ← commandLocals b body false
      if let some init := initCode d.module d.top p body.hi [] 256 then
        guard (init.writes.all fun r => slot+4 ≤ r.lo || r.hi ≤ slot)
        return ← startup d slot q stop s fuel
      let world ← startup d slot p body.hi ⟨s.world,d.top,List.replicate n 0,[],0,0⟩ fuel
      return ← startup d slot q stop {s with world} fuel
    if op == 35 then
      let base ← baseGlobal b a
      return ← startup d slot q stop {s with stack := base :: s.stack} fuel
    guard ([26,32,33,34,54,65,106].contains op)
    startup d slot q stop (← nextFrame d s op a) fuel

private def installed (m : Module) (start slot : Nat) (writes : List Span) : Option Unit := do
  guard (writes.all fun r => slot+4 ≤ r.lo || r.hi ≤ slot)
  let names := [("lotus_arena_create_labeled",Service.create),
    ("lotus_bus_queue_create",Service.makeQueue),("lotus_bus_set_queue",Service.setQueue)]
  let calls ← resolveCalls m false (names.map fun (n,k) => (n.toList.map Char.toNat,k))
  let size ← memorySize m.bytes
  let d : Driver := ⟨m,size,0,[],calls,[]⟩
  let body ← entryBody m start [96,0,0]
  let (n,p) ← commandLocals m.bytes body false
  let world ← startup d slot p body.hi ⟨{phase := .environment},size,List.replicate n 0,[],0,0⟩ 256
  guard (world.phase == .installed && world.arenas == 1 &&
    HaleCommand.load slot 4 world.memory == some (handle 0))

def linked (b : Bytes) (name : List Nat) (arity : Nat) : Option Code := do
  let m ← openModule b
  let e ← findSection b 7 8 64
  let (exports,q) ← read b e.lo
  let f ← findExport b name q exports
  guard (arity ≤ 32)
  let sig := [0x60,arity] ++ List.replicate arity 0x7e ++ [1,0x7e]
  let frame ← activate b (← entryBody m f sig) (inputs arity)
  let mut writes := []
  let mut first := frame
  if byte b frame.pc == 0x10 then
    let (init,p) ← read b (frame.pc+1)
    if let some boot := initEntry m init then
      let init ← initCode m (← memorySize b) boot.lo boot.hi [] 256
      writes := init.writes
      first := {frame with pc := p}
  let code ← go m arity first [] .initial [] 512
  if let some slot := code.parent then
    let start ← findExport b ("_hale_start".toList.map Char.toNat) q exports
    installed m start slot writes
  return code

-- At a retained Hale entry the hidden i32 is the caller's parent.
-- No constructor, JS argument conversion or startup load precedes it.
def ordinary (b : Bytes) (name : List Nat) (arity : Nat) : Option Code := do
  guard (arity ≤ 32)
  let m ← openModule b
  let body ← namedBody b name arity true
  let frame ← activate b body (.parent :: inputs arity)
  go m arity frame [] .supplied [] 512

def execute (code : Option Code) (xs : List W) : Option W := do
  let c ← code
  guard (xs.length = c.arity)
  evaluate xs c.value c.slots

end HaleWasm.Count
namespace HaleWasm.Count
open HaleIR.Quantity hiding W
open HaleWord (W)

theorem residual (x : W) (d : Nat) (ok : Valid d) :
    x - x.sdiv (divisor d) * divisor d = x.srem (divisor d) := by
  have laws := defined d ok x
  have exactSum : (x.sdiv (divisor d)).toInt * (divisor d).toInt +
      (x.srem (divisor d)).toInt = x.toInt := by
    rw [laws.quotient, laws.encoded, laws.remainder, Int.mul_comm, Int.mul_tdiv_add_tmod]
  have bits := congrArg (BitVec.ofInt 64) exactSum
  simp only [BitVec.ofInt_add,BitVec.ofInt_mul,BitVec.ofInt_toInt] at bits
  rw [BitVec.sub_eq_iff_eq_add,BitVec.add_comm]
  exact bits.symm

theorem absWord (r : W) :
    (r ^^^ r.sshiftRight 63) - r.sshiftRight 63 = magnitude r := by
  unfold BitVec.sshiftRight magnitude
  rw [Int.shiftRight_eq_div_pow]
  have lo := BitVec.le_toInt r
  have hi := BitVec.toInt_lt (x:=r)
  split
  · rw [show r.toInt / (↑(2^63 : Nat) : Int) = -1 by omega,
      show BitVec.ofInt 64 (-1) = BitVec.allOnes 64 by decide,
      BitVec.xor_allOnes, BitVec.not_eq_neg_add,
      show BitVec.allOnes 64 = -1 by decide]
    simp [BitVec.sub_eq_add_neg, BitVec.add_assoc]
  · rw [show r.toInt / (↑(2^63 : Nat) : Int) = 0 by omega]
    simp

theorem sameOrder (a b : W) (x : 0 ≤ a.toInt) (y : 0 ≤ b.toInt) :
    a < b ↔ a.toInt < b.toInt := by
  have h := a.isLt
  have g := b.isLt
  rw [BitVec.lt_def]
  simp only [BitVec.toInt_eq_toNat_cond] at x y ⊢
  split <;> split <;> omega

theorem magnitudeOrder (x : W) (d : Nat) (ok : Valid d) :
    let r := x.srem (divisor d)
    let m := magnitude r
    divisor d - m < m ↔ (divisor d - m).toInt < m.toInt := by
  have laws := defined d ok x
  have pos : (0 : Int) < d := by omega
  have lo := Int.lt_tmod_of_pos x.toInt pos
  have hi := Int.tmod_lt_of_pos x.toInt pos
  have rem := laws.remainder
  dsimp only
  apply sameOrder
  · rw [laws.subtraction]
    unfold magnitude
    split <;> simp only [laws.negation, laws.remainder] <;> omega
  · unfold magnitude
    split <;> simp only [laws.negation, laws.remainder] <;> omega

end HaleWasm.Count
