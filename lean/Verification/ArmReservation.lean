/- AAPCS64 integer instructions for a private reservation. X0 is the
   arena, X1 the size and X2 the alignment. Stack pairs are separate
   from data stores. An opaque frame pointer cannot supply an address
   or value until restored. -/
namespace HaleMachine.Arm

structure Frame where
  cpu : State := {}
  depth : Nat := 0
  slots : List (Nat × Term) := []
  framePointer : Bool := false

def Frame.read (s : Frame) (r : Nat) : Option Term := do
  guard (r != 18 && !(r == 29 && s.framePointer))
  return if r == 31 then .lit 0 else s.cpu.get r

def Frame.write (s : Frame) (r : Nat) (v : Term) : Option Frame := do
  guard (r != 18 && r < 31)
  return {s with cpu := s.cpu.put r v, framePointer := s.framePointer && r != 29}

def add (x : Term) (off : Nat) : Term := .add x (.lit (BitVec.ofNat 64 off))

-- All stack offsets are from the lowest address of the live frame.
-- Admit one aligned pre-index allocation and its post-index release.
def pair (s : Frame) (op rt rt2 imm : Nat) : Option Frame := do
  guard (rt != rt2 && rt < 31 && rt2 < 31)
  let push := op == 0xa9800000
  let pop := op == 0xa8c00000
  let off := if push || pop then 0 else imm * 8
  if push then
    guard (s.depth == 0 && 64 ≤ imm && imm % 2 == 0)
  else
    guard (imm < 64)
  let depth := if push then (128 - imm) * 8 else s.depth
  guard (off + 16 ≤ depth)
  if push || op == 0xa9000000 then
    let a ← s.read rt
    let b ← s.read rt2
    return {s with depth, slots := (off,a)::(off+8,b)::s.slots}
  guard (op == 0xa9400000 || pop)
  let a ← s.slots.lookup off
  let b ← s.slots.lookup (off+8)
  let t ← (← s.write rt a).write rt2 b
  if pop then
    guard (imm * 8 == depth)
    return {t with depth := 0, slots := []}
  return t

inductive Next where
  | go (s : Frame)
  | fork (c : Test) (yes no : Nat)
  | done (t : Tree)

def step (w pc : Nat) (s : Frame) : Option Next := do
  let rd := w % 32
  let rn := (w >>> 5) % 32
  let rm := (w >>> 16) % 32
  let rt2 := (w >>> 10) % 32
  let imm := (w >>> 10) % 4096
  let op := w &&& 0xffc00000
  if w == 0xd65f03c0 then
    let saved := [19,20,21,22,23,24,25,26,27,28,29,30]
    return .done (if s.depth == 0 && !s.framePointer && saved.all (fun r => s.cpu.get r == .arg r)
      then .ret (s.cpu.get 0) s.cpu.stores.reverse else .stuck)
  if w &&& 0xff000000 == 0xb4000000 then
    let dest ← rel 21 (((w >>> 5) % 2^19) * 4) pc
    return .fork (.equal (← s.read rd) (.lit 0)) dest (pc+4)
  if w &&& 0xff00001f == 0x54000009 then
    let (a,b) ← s.cpu.flags
    let dest ← rel 21 (((w >>> 5) % 2^19) * 4) pc
    return .fork (.lessEq a b) dest (pc+4)
  if rn == 31 && [0xa9800000,0xa9000000,0xa9400000,0xa8c00000].contains op then
    return .go (← pair s op rd rt2 ((w >>> 15) % 128))
  if op == 0x91000000 && rn == 31 then
    guard (rd == 29 && imm < s.depth)
    return .go {s with framePointer := true}
  if op == 0x52800000 then
    -- MOVZ Wd zero-extends the halfword after the encoded shift.
    let n := ((w >>> 5) % 65536) <<< (16 * ((w >>> 21) % 2))
    return .go (← s.write rd (.lit (BitVec.ofNat 64 n)))
  if (op == 0xf1000000 || w &&& 0xffe0fc00 == 0xeb000000) && rd == 31 then
    guard (op != 0xf1000000 || rn != 31)
    let a ← s.read rn
    let b ← if op == 0xf1000000 then pure (Term.lit (BitVec.ofNat 64 imm)) else s.read rm
    return .go {s with cpu := {s.cpu with flags := some (a,b)}}
  if w &&& 0xffe00800 == 0x9a800000 then
    let (a,b) ← s.cpu.flags
    let x ← s.read rn
    let y ← s.read rm
    let other := if w &&& 0x400 == 0 then y else add y 1
    let t ← match (w >>> 12) % 16 with
      | 0 => some (Term.equal a b x other)
      | 8 => some (Term.less b a x other)
      | _ => none
    return .go (← s.write rd t)
  if op == 0x91000000 || op == 0xd1000000 then
    guard (rn != 31)
    let x ← s.read rn
    let t := if op == 0x91000000 then add x imm else Term.sub x (.lit (BitVec.ofNat 64 imm))
    return .go (← s.write rd t)
  let alu := w &&& 0xffe0fc00
  if [0x8b000000,0xcb000000,0x8a000000].contains alu then
    let x ← s.read rn
    let y ← s.read rm
    let t := if alu == 0x8b000000 then Term.add x y else
      if alu == 0xcb000000 then Term.sub x y else Term.and x y
    return .go (← s.write rd t)
  guard (rn != 31)
  let base ← s.read rn
  if op == 0xf9000000 then
    let v ← s.read rd
    return .go {s with cpu := {s.cpu with stores := (add base (8*imm),v)::s.cpu.stores}}
  guard s.cpu.stores.isEmpty
  if op == 0xf9400000 then
    return .go (← s.write rd (.load (add base (8*imm))))
  if op == 0xa9400000 then
    let off := (w >>> 15) % 128
    guard (off < 64 && rd != rt2)
    let t ← s.write rd (.load (add base (8*off)))
    return .go (← t.write rt2 (.load (add base (8*off+8))))
  none

def explore (code : List Nat) : Nat → Nat → Frame → Tree
  | 0, pc, s => .leave pc s.cpu.stores.reverse
  | fuel+1, pc, s =>
    match (le32 code pc).bind (fun w => step w pc s) with
    | none => .leave pc s.cpu.stores.reverse
    | some (.go next) => explore code fuel (pc+4) next
    | some (.fork c yes no) => .branch c (explore code fuel yes s) (explore code fuel no s)
    | some (.done t) => t

def decode (code : List Nat) := explore code 96 0 {}
@[simp] def abi : Convention := ⟨decode,0,1⟩
end HaleMachine.Arm
