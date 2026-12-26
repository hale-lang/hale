/- Floating-point instructions of a native cell, read into the numbers
   of the reader (`Fv`, `Floats`). This is what one instruction does to
   the registers, for the reader to step with: conversion from a signed
   word, moves, the four arithmetic operations, a comparison with the
   choice or branch that follows it, and the conversion back that drops
   the fraction. A bit pattern that is not zero or a normal number has
   no value here, and an instruction that needs one is refused. -/
namespace HaleRaster
namespace Native

/-- The constant of an ARM64 FMOV with an 8-bit immediate. -/
def armConstant (imm8 : Nat) : Option Rat :=
  let sign : Nat := imm8 / 128
  let b6 : Nat := imm8 / 64 % 2
  -- The exponent is NOT(b6), b6 eight times, then two more bits.
  let exponent := (1 - b6) * 1024 + b6 * 1020 + imm8 / 16 % 4
  HaleRound.ofBits (sign * 2^63 + exponent * 2^52 + (imm8 % 16) * 2^48)

/-- A choice by the condition of an ARM64 instruction after a
    comparison of `a` with `b`: `yes` where the condition holds. -/
def armChoice (cond : Nat) (a b yes no : Fv) : Option Fv :=
  match cond with
  | 8 | 12 => some (.pick false b a yes no)        -- HI, GT: a above b
  | 2 | 5 | 10 => some (.pick true b a yes no)     -- HS, PL, GE: a at least b
  | 3 | 4 | 11 => some (.pick false a b yes no)    -- LO, MI, LT: a below b
  | 9 | 13 => some (.pick true a b yes no)         -- LS, LE: a at most b
  | _ => none

/-- Each lane of two registers combined. -/
def lanes2 (f : Lane → Lane → Option Lane) (a b : Lane × Lane) : Option (Lane × Lane) := do
  pure (← f a.1 b.1, ← f a.2 b.2)

/-- One ARM64 instruction on vector registers of two 64-bit lanes (the
    `.2D` forms), and loads and stores of 128 bits at an offset from the
    stack pointer, which are slots of the frame. -/
def armVector (pc w : Nat) (s : State) (f : Floats) : Option FStep := do
  let rd := w % 32
  let rn := (w >>> 5) % 32
  let rm := (w >>> 16) % 32
  let go := fun (f : Floats) => some (FStep.go (pc+4) s f)
  let num := fun (op : Fv → Fv → Fv) (x y : Lane) => do
    pure (Lane.num (op (← x.number) (← y.number)))
  -- FMOV Vd.2D,#imm8: the constant in both lanes.
  if w &&& 0xfff8fc00 == 0x6f00f400 then
    let v ← armConstant ((((w >>> 16) % 8) <<< 5) + (w >>> 5) % 32)
    return ← go (f.vset rd (.num (.lit v), .num (.lit v)))
  -- DUP Vd.2D,Xn: a word in both lanes.
  if w &&& 0xfffffc00 == 0x4e080c00 then
    guard (rn != 31)
    return ← go (f.vset rd (.word (s.get rn), .word (s.get rn)))
  -- DUP Vd.2D,Vn.D[i]: one lane in both.
  if w &&& 0xffeffc00 == 0x4e080400 then
    let (a, b) ← f.vread rn
    let l := if (w >>> 20) % 2 == 0 then a else b
    return ← go (f.vset rd (l, l))
  -- INS Vd.D[i],Xn: a word in one lane.
  if w &&& 0xffeffc00 == 0x4e081c00 then
    guard (rn != 31)
    let (a, b) ← f.vread rd
    let l := Lane.word (s.get rn)
    return ← go (f.vset rd (if (w >>> 20) % 2 == 0 then (l, b) else (a, l)))
  -- ADD and SUB Vd.2D: integer lanes.
  if w &&& 0xffe0fc00 == 0x4ee08400 || w &&& 0xffe0fc00 == 0x6ee08400 then
    let op := if w &&& 0xffe0fc00 == 0x4ee08400 then HaleTrace.Term.add else HaleTrace.Term.sub
    let v ← lanes2 (fun x y => do pure (Lane.word (op (← x.asWord) (← y.asWord))))
      (← f.vread rn) (← f.vread rm)
    return ← go (f.vset rd v)
  -- SCVTF Vd.2D,Vn.2D: each word lane converted.
  if w &&& 0xfffffc00 == 0x4e61d800 then
    let (a, b) ← f.vread rn
    return ← go (f.vset rd (.num (.ofWord (← a.asWord)), .num (.ofWord (← b.asWord))))
  -- FADD, FSUB, FMUL, FDIV Vd.2D.
  let arith : Option (Fv → Fv → Fv) :=
    match w &&& 0xffe0fc00 with
    | 0x4e60d400 => some .add
    | 0x4ee0d400 => some .sub
    | 0x6e60dc00 => some .mul
    | 0x6e60fc00 => some .div
    | _ => none
  if let some op := arith then
    return ← go (f.vset rd (← lanes2 (num op) (← f.vread rn) (← f.vread rm)))
  -- FCMGE and FCMGT Vd.2D,Vn.2D,Vm.2D: Vn at least (above) Vm.
  if w &&& 0xffe0fc00 == 0x6e60e400 || w &&& 0xffe0fc00 == 0x6ee0e400 then
    let closed := w &&& 0xffe0fc00 == 0x6e60e400
    let v ← lanes2 (fun x y => do pure (Lane.mask closed (← y.number) (← x.number)))
      (← f.vread rn) (← f.vread rm)
    return ← go (f.vset rd v)
  -- BSL Vd.16B,Vn.16B,Vm.16B: Vn where Vd's lane is set, Vm elsewhere.
  if w &&& 0xffe0fc00 == 0x6e601c00 then
    let pickL := fun (c x y : Lane) => match c with
      | .mask closed l r => do pure (Lane.num (.pick closed l r (← x.number) (← y.number)))
      | _ => none
    let (c0, c1) ← f.vread rd
    let (x0, x1) ← f.vread rn
    let (y0, y1) ← f.vread rm
    return ← go (f.vset rd (← pickL c0 x0 y0, ← pickL c1 x1 y1))
  -- FADDP Dd,Vn.2D: the sum of the two lanes.
  if w &&& 0xfffffc00 == 0x7e70d800 then
    let (a, b) ← f.vread rn
    return ← go (f.set rd (.add (← a.number) (← b.number)))
  -- STR and LDR Qt,[SP,#imm], STP and LDP Qt1,Qt2,[SP,#imm]: slots of
  -- eight bytes, two to a register. Both lanes of a stored register have
  -- to be numbers.
  let store := fun (sf : State × Floats) (t : Nat) (o : Int) => do
    let (s, f) := sf
    let (a, b) ← f.vread t
    let (s, f) ← f.store s o (← a.number)
    f.store s (o + 8) (← b.number)
  let load := fun (sf : State × Floats) (t : Nat) (o : Int) => do
    let (s, f) := sf
    pure (s, f.vset t (.num (← f.load s o), .num (← f.load s (o + 8))))
  let goes := fun (sf : State × Floats) => some (FStep.go (pc+4) sf.1 sf.2)
  if w &&& 0xffc00000 == 0x3d800000 || w &&& 0xffc00000 == 0x3dc00000 then
    guard (rn == 31)
    let o := s.sp + 16 * ((w >>> 10) % 4096 : Nat)
    if w &&& 0xffc00000 == 0x3d800000 then return ← goes (← store (s, f) rd o)
    else return ← goes (← load (s, f) rd o)
  if w &&& 0xffc00000 == 0xad000000 || w &&& 0xffc00000 == 0xad400000 then
    guard (rn == 31)
    let t2 := (w >>> 10) % 32
    let o := s.sp + 16 * HaleTrace.signed ((w >>> 15) % 128) 7
    if w &&& 0xffc00000 == 0xad000000 then return ← goes (← store (← store (s, f) rd o) t2 (o + 16))
    else
      -- A pair load into one register twice is unpredictable.
      guard (rd != t2)
      return ← goes (← load (← load (s, f) rd o) t2 (o + 16))
  none

/-- One ARM64 instruction on binary64 registers, given its word and its
    place. A register written by FCVTZS gets a word no rule knows, under
    a name that the floating-point side keeps the number for. B.cond
    right after a comparison of two numbers is a branch on them. -/
def armFloat (pc w : Nat) (s : State) (f : Floats) : Option FStep := do
  let rd := w % 32
  let rn := (w >>> 5) % 32
  let rm := (w >>> 16) % 32
  let go := fun (s : State) (f : Floats) => some (FStep.go (pc+4) s f)
  -- FADD, FSUB, FMUL, FDIV on D registers.
  if w &&& 0xffe0fc00 == 0x1e602800 then return ← go s (f.set rd (.add (← f.read rn) (← f.read rm)))
  if w &&& 0xffe0fc00 == 0x1e603800 then return ← go s (f.set rd (.sub (← f.read rn) (← f.read rm)))
  if w &&& 0xffe0fc00 == 0x1e600800 then return ← go s (f.set rd (.mul (← f.read rn) (← f.read rm)))
  if w &&& 0xffe0fc00 == 0x1e601800 then return ← go s (f.set rd (.div (← f.read rn) (← f.read rm)))
  -- SCVTF Dd,Xn: a signed word converted.
  if w &&& 0xfffffc00 == 0x9e620000 then
    guard (rn != 31)
    return ← go s (f.set rd (.ofWord (s.get rn)))
  -- FMOV Dd,#imm8.
  if w &&& 0xffe01fe0 == 0x1e601000 then
    return ← go s (f.set rd (.lit (← armConstant ((w >>> 13) % 256))))
  -- FMOV Dd,Xn: the double whose bits the word holds.
  if w &&& 0xfffffc00 == 0x9e670000 then
    guard (rn != 31)
    let t := fold (s.get rn)
    match t with
    | .lit bits => return ← go s (f.set rd (.lit (← HaleRound.ofBits bits)))
    | t => return ← go s (f.set rd (.bits t))
  -- FMOV Dd,Dn.
  if w &&& 0xfffffc00 == 0x1e604000 then return ← go s (f.set rd (← f.read rn))
  -- FCMP Dn,Dm.
  if w &&& 0xffe0fc1f == 0x1e602000 then
    return ← go {s with flags := none, carry := none}
      {f with compared := some (← f.read rn, ← f.read rm)}
  -- FCSEL Dd,Dn,Dm,cond, after FCMP: the integer flags are unknown
  -- then. After an integer comparison they are known, and this is no
  -- reading of the choice.
  if w &&& 0xffe00c00 == 0x1e600c00 then
    guard s.flags.isNone
    let (x, y) ← f.compared
    return ← go s (f.set rd (← armChoice ((w >>> 12) % 16) x y (← f.read rn) (← f.read rm)))
  -- FCVTZS Xd,Dn: the number with its fraction dropped.
  if w &&& 0xfffffc00 == 0x9e780000 then
    guard (rd != 31)
    let name := 2^40 + f.dropped.length
    let v ← f.read rn
    return ← go (s.put rd (.fresh name)) {f with dropped := (name, v) :: f.dropped}
  -- B.cond after FCMP: a branch on the numbers compared. The flags of
  -- the integer side are unknown after FCMP, so the integer reader
  -- refuses such a branch and this is its only reading.
  if w &&& 0xff000010 == 0x54000000 then
    guard s.flags.isNone
    let (x, y) ← f.compared
    let d := HaleTrace.signed ((w >>> 5) % 2^19) 19
    let taken : Int := (pc : Int) + 4 * d
    guard (taken ≥ 0)
    match ← armChoice (w % 16) x y (.lit 1) (.lit 0) with
    | .pick closed l r (.lit 1) (.lit 0) =>
      return .fork closed l r taken.toNat (pc+4) s f
    | _ => none
  armVector pc w s f

/-! ### x86-64, the VEX scalar forms -/

/-- The second source of a VEX instruction: a register, a slot of the
    frame, or eight bytes of the image's read-only data at a
    displacement from the instruction's end. -/
inductive Operand where
  | reg (r : Nat)
  | slot (offset : Int)
  | rip (displacement : Int)

/-- One x86-64 instruction with a VEX prefix on scalar binary64
    registers. `fetch` reads a byte of `main` at an offset, `base` is
    the address of `main`, and `data` the image's read-only bytes as
    address, length and number. The result is the place after the
    instruction and the two sides of the state. A constant has to be a
    zero or a normal number. -/
def sysFloat (base : Nat) (data : List (Nat × Nat × Nat)) (fetch : Nat → Option Nat)
    (pc : Nat) (s : State) (f : Floats) : Option FStep := do
  let b0 ← fetch pc
  -- The prefix: the opcode map, the operand-size bit, the extensions of
  -- the two register fields, the first source, the vector length and the
  -- operand kind.
  let (map, wide, extR, extB, first, long, pp, at_) ←
    if b0 == 0xc5 then do
      let b1 ← fetch (pc+1)
      pure (1, false, b1 / 128 == 0, false, 15 - b1 / 8 % 16, b1 / 4 % 2 == 1, b1 % 4, pc+2)
    else if b0 == 0xc4 then do
      let b1 ← fetch (pc+1)
      let b2 ← fetch (pc+2)
      -- An index register is not used by these forms.
      guard (b1 / 64 % 2 == 1)
      pure (b1 % 32, b2 / 128 == 1, b1 / 128 == 0, b1 / 32 % 2 == 0, 15 - b2 / 8 % 16,
        b2 / 4 % 2 == 1, b2 % 4, pc+3)
    else none
  -- Every form read here is a 128-bit one: a 256-bit encoding is not.
  guard (!long)
  let op ← fetch at_
  let m ← fetch (at_+1)
  let reg := m / 8 % 8 + (if extR then 8 else 0)
  let (operand, after) ←
    if m / 64 == 3 then pure (Operand.reg (m % 8 + (if extB then 8 else 0)), at_+2)
    else if m / 64 == 1 && m % 8 == 4 then do
      guard ((← fetch (at_+2)) == 0x24)
      pure (Operand.slot (s.sp + HaleTrace.signed (← fetch (at_+3)) 8), at_+4)
    else if m / 64 == 0 && m % 8 == 5 then do
      let d := (← fetch (at_+2)) + 256 * (← fetch (at_+3)) + 65536 * (← fetch (at_+4)) +
        16777216 * (← fetch (at_+5))
      pure (Operand.rip (HaleTrace.signed d 32), at_+6)
    else none
  -- The number at the operand. `extra` is how many immediate bytes
  -- follow it, which a displacement from the instruction's end counts,
  -- and `width` how many bytes the instruction reads there: all of them
  -- have to be read-only bytes of the image. A frame slot is eight.
  let value (extra : Nat) (width : Nat := 8) : Option Fv :=
    match operand with
    | .reg r => f.read r
    | .slot o => do
      guard (width == 8)
      f.load s o
    | .rip d => do
      let a := ((base + after + extra : Nat) : Int) + d
      guard (a ≥ 0)
      let (b, _, v) ← data.find? fun e => e.1 ≤ a.toNat && a.toNat + width ≤ e.1 + e.2.1
      return .lit (← HaleRound.ofBits ((v >>> (8 * (a.toNat - b))) % 2^64))
  if map == 1 && pp == 3 then
    -- VADDSD, VMULSD, VSUBSD, VDIVSD.
    if op == 0x58 || op == 0x59 || op == 0x5c || op == 0x5e then
      let x ← f.read first
      let y ← value 0
      let v := if op == 0x58 then Fv.add x y else if op == 0x59 then .mul x y
        else if op == 0x5c then .sub x y else .div x y
      return .go after s (f.set reg v)
    -- VMOVSD to a register, and VMOVDDUP, which puts the number in
    -- both halves: only the low one is read by a scalar form.
    if op == 0x10 || op == 0x12 then return .go after s (f.set reg (← value 0))
    -- VMOVSD from a register: to another, or to a slot of the frame.
    if op == 0x11 then
      let v ← f.read reg
      match operand with
      | .reg r => return .go after s (f.set r v)
      | .slot o =>
        let (s, f) ← f.store s o v
        return .go after s f
      | .rip _ => none
    -- VCVTSI2SD from a 64-bit register.
    if op == 0x2a then
      let .reg r := operand | none
      guard (wide && r != 4)
      return .go after s (f.set reg (.ofWord (s.get r)))
    -- VCVTTSD2SI to a 64-bit register: the fraction dropped.
    if op == 0x2c then
      guard (wide && reg != 4)
      let name := 2^40 + f.dropped.length
      let v ← value 0
      return .go after (s.put reg (.fresh name)) {f with dropped := (name, v) :: f.dropped}
    -- VCMPSD with a predicate: the register holds the outcome.
    if op == 0xc2 then
      let x ← f.read first
      let y ← value 1
      let outcome ← match ← fetch after with
        | 1 => some (false, x, y)
        | 2 => some (true, x, y)
        | 5 => some (true, y, x)
        | 6 => some (false, y, x)
        | _ => none
      let regs := f.regs.filter (·.1 != reg)
      let masks := (reg, outcome) :: f.masks.filter (·.1 != reg)
      return .go (after+1) s {f with regs, masks}
    none
  if map == 1 && op == 0x57 && (pp == 0 || pp == 1) then
    -- VXORPS and VXORPD of a register with itself: zero bits, the
    -- positive zero.
    let .reg r := operand | none
    guard (r == first)
    return .go after s (f.set reg (.bits (.lit 0)))
  if map == 1 && pp == 1 && op == 0x2e then
    -- VUCOMISD: the register compared with the operand.
    let compared := some (← f.read reg, ← value 0)
    return .go after {s with flags := none, carry := none} {f with compared}
  if map == 3 && pp == 1 && op == 0x4b then
    -- VBLENDVPD: the operand where the outcome held, the first source
    -- elsewhere. W is 0 in its only encoding, and a memory operand is
    -- sixteen bytes.
    guard (!wide)
    let no ← f.read first
    let yes ← value 1 16
    let (closed, low, high) ← f.masks.lookup ((← fetch after) / 16)
    return .go (after+1) s (f.set reg (.pick closed low high yes no))
  none

/-- A conditional jump right after VUCOMISD: a branch on the numbers it
    compared. VUCOMISD of `a` with `b` sets the carry where `a` is below
    `b` and zero where they are equal; neither is a NaN here. JB, JAE,
    JBE and JA are read; any other condition is not. -/
def sysBranch (fetch : Nat → Option Nat) (pc : Nat) (s : State) (f : Floats) :
    Option FStep := do
  guard s.flags.isNone
  let (x, y) ← f.compared
  let b0 ← fetch pc
  let (cc, len, d) ← if 0x70 ≤ b0 && b0 < 0x80 then do
      pure (b0 % 16, 2, HaleTrace.signed (← fetch (pc+1)) 8)
    else if b0 == 0x0f then do
      let b1 ← fetch (pc+1)
      guard (0x80 ≤ b1 && b1 < 0x90)
      let d := (← fetch (pc+2)) + 256 * (← fetch (pc+3)) + 65536 * (← fetch (pc+4)) +
        16777216 * (← fetch (pc+5))
      pure (b1 % 16, 6, HaleTrace.signed d 32)
    else none
  let taken : Int := ((pc + len : Nat) : Int) + d
  guard (taken ≥ 0)
  match cc with
  | 2 => return .fork false x y taken.toNat (pc + len) s f
  | 3 => return .fork true y x taken.toNat (pc + len) s f
  | 6 => return .fork true x y taken.toNat (pc + len) s f
  | 7 => return .fork false y x taken.toNat (pc + len) s f
  | _ => none

/-! ### A linked command that shades in floating point -/

/-- A word with draw `k` renamed to the first draw. -/
def Sym.redraw (k : Nat) : Sym → Sym
  | .arg n => if n == drawAt k then .arg (drawAt 0) else .arg n
  | .plus b d => .plus (Sym.redraw k b) d
  | .add a b => .add (Sym.redraw k a) (Sym.redraw k b)
  | .sub a b => .sub (Sym.redraw k a) (Sym.redraw k b)
  | .mul a b => .mul (Sym.redraw k a) (Sym.redraw k b)
  | .band a b => .band (Sym.redraw k a) (Sym.redraw k b)
  | .bor a b => .bor (Sym.redraw k a) (Sym.redraw k b)
  | .bxor a b => .bxor (Sym.redraw k a) (Sym.redraw k b)
  | .shl a n => .shl (Sym.redraw k a) n
  | .shr a n => .shr (Sym.redraw k a) n
  | .pick bytes rel a b t f =>
    .pick bytes rel (Sym.redraw k a) (Sym.redraw k b) (Sym.redraw k t) (Sym.redraw k f)
  | t => t

/-- The draws a word reads, and the registers. -/
def Sym.inputs : Sym → List Nat
  | .arg n => [n]
  | .plus b _ | .shl b _ | .shr b _ => Sym.inputs b
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b => Sym.inputs a ++ Sym.inputs b
  | .pick _ _ a b t f => Sym.inputs a ++ Sym.inputs b ++ Sym.inputs t ++ Sym.inputs f
  | _ => []

def Fv.redraw (k : Nat) : Fv → Fv
  | .ofWord t => .ofWord (Sym.redraw k t)
  | .bits t => .bits (Sym.redraw k t)
  | .add a b => .add (Fv.redraw k a) (Fv.redraw k b)
  | .sub a b => .sub (Fv.redraw k a) (Fv.redraw k b)
  | .mul a b => .mul (Fv.redraw k a) (Fv.redraw k b)
  | .div a b => .div (Fv.redraw k a) (Fv.redraw k b)
  | .pick c l r h m => .pick c (Fv.redraw k l) (Fv.redraw k r) (Fv.redraw k h) (Fv.redraw k m)
  | v => v

/-- The words a number reads: draws and registers. -/
def Fv.inputs : Fv → List Nat
  | .ofWord t | .bits t => (fold t).inputs
  | .add a b | .sub a b | .mul a b | .div a b => Fv.inputs a ++ Fv.inputs b
  | .pick _ l r h m => Fv.inputs l ++ Fv.inputs r ++ Fv.inputs h ++ Fv.inputs m
  | _ => []

/-- The frame slots a number reads, by offset above the cell's stack
    pointer. -/
def Fv.slotsRead : Fv → List Int
  | .slot o => [o]
  | .add a b | .sub a b | .mul a b | .div a b => Fv.slotsRead a ++ Fv.slotsRead b
  | .pick _ l r h m => Fv.slotsRead l ++ Fv.slotsRead r ++ Fv.slotsRead h ++ Fv.slotsRead m
  | _ => []

/-- The draws a number reads, counted from the first. -/
def Fv.draws (v : Fv) : List Nat :=
  (v.inputs.filterMap fun n => if n ≥ drawAt 0 then some (n - drawAt 0) else none).eraseDups

/-- A sum as the tree in which the code adds its draws' values, and the
    value of each draw as a function of it: a part that reads one draw
    is that draw's value. -/
def shapeOf : Fv → Option (HaleRaster.Float.Shape × List (Nat × Fv))
  | .add a b =>
    match (Fv.add a b).draws with
    | [k] => some (.draw k, [(k, (Fv.add a b).redraw k)])
    | _ => do
      let (x, l) ← shapeOf a
      let (y, r) ← shapeOf b
      pure (.add x y, l ++ r)
  | v =>
    match v.draws with
    | [k] => some (.draw k, [(k, v.redraw k)])
    | _ => none

/-- A number of the reader as a number of the comparison. A word is its
    expression over the inputs in `order`, and a register the cell is
    entered with is an input of the cell. The caller's number in a
    register has none. -/
def Fv.toNum (order : List Nat) : Fv → Option HaleRaster.Float.Num
  | .lit v => some (.lit v)
  | .ofWord t => (HaleTrace.Term.expr order (fold t)).map .word
  | .bits t => (HaleTrace.Term.expr order (fold t)).map .bits
  | .entry r => some (.input r)
  | .add a b => do pure (.add (← Fv.toNum order a) (← Fv.toNum order b))
  | .sub a b => do pure (.sub (← Fv.toNum order a) (← Fv.toNum order b))
  | .mul a b => do pure (.mul (← Fv.toNum order a) (← Fv.toNum order b))
  | .div a b => do pure (.div (← Fv.toNum order a) (← Fv.toNum order b))
  | .pick c l r h m => do
    pure (.pick c (← Fv.toNum order l) (← Fv.toNum order r) (← Fv.toNum order h) (← Fv.toNum order m))
  | .saved _ => none
  | .slot o => some (.input (slotName o))

/-- A cell that shades in floating point: the value of each draw, as a
    function of it, the tree its sum is added in, the scale and the
    offset of the print, and what the run between cells needs of it. -/
structure FloatCell where
  shades : List Fv
  sum : HaleRaster.Float.Shape
  scale : Fv
  offset : Fv
  reads : List Nat
  kept : List Nat
  span : Nat
  format : Nat
  leave : Nat
  floats : List Nat
  slotReads : List Int
  writes : List (Int × Nat)

/-- A word that is a number with its fraction dropped, where that number
    is the code's sum of `count` draws' values, scaled and offset: the
    scale, the offset, the tree of the sum and each draw's value as a
    function of it. Each value added has to read one draw. -/
def floatPrint (f : Floats) (word : Sym) (count : Nat) :
    Option (Fv × Fv × HaleRaster.Float.Shape × List Fv) := do
  let .fresh name := fold word | none
  let printed ← f.dropped.lookup name
  let .add (.mul total scale) offset := printed | none
  guard (scale.draws.isEmpty && offset.draws.isEmpty)
  let (sum, leaves) ← shapeOf total
  let shades ← (List.range count).mapM fun k => leaves.lookup k
  return (scale, offset, sum, shades)

/-- Read the cell at `enter`, which ends in the print of a number with
    its fraction dropped: the code's sum of its draws' values, scaled
    and offset. Each value added has to read one draw. Which draws the
    sum adds, each once, is the comparison's to check. -/
def floatCell (a : Arch) (im : Image) (draw : Int) (bound count : Nat)
    (pins : List (Nat × Nat)) (enter : Nat) (quiet : List Int := []) : Option FloatCell := do
  let initial := entered a pins []
  let (p, s, f, span) ← body a im draw bound count pins enter quiet
    (fun target => target ≥ 0 && im.services.lookup target.toNat == some .print) []
  let (_, leave) ← a.call p
  let .image format := fold (s.get a.first) | none
  guard (format ≥ 0 && im.formats.contains format.toNat && a.ready s && s.sp == depth)
  let word ← a.printed s
  let (scale, offset, sum, shades) ← floatPrint f word count
  let kept := a.keep.filter fun r => fold (s.get r) == initial.get r
  let floats := a.floatKeep.filter fun r =>
    (f.called a.floatKeep a.floatCount).read r == some (.entry r)
  let parts := scale :: offset :: shades
  let reads := ((parts.flatMap Fv.inputs).filter (· < drawAt 0)).eraseDups
  let slotReads := (parts.flatMap Fv.slotsRead).eraseDups
  guard (slotReads.all (· ≥ 0))
  -- What the cell writes above its stack pointer: the slots of its
  -- frame. A frame whose address a call could have is not read here.
  guard (!s.exposed)
  -- Every slot the cell held or stored on the way, kept where a later
  -- store or a raise of the stack pointer took it out of the frame; a
  -- slot it was given counts too, and so does each register it saved to
  -- the stack. Of a slot that reaches below its stack pointer, the part
  -- above it: below, the call it makes forgets all.
  let held : List (Int × Nat) := (s.frame.map fun e => (e.1, e.2.1)) ++
    (s.saved.map fun e => (e.1, 8)) ++ f.frame.map (fun e => (e.1, 8)) ++ f.wrote
  let writes : List (Int × Nat) := held.filterMap fun (o, n) =>
    if o ≥ depth then some (o - depth, n)
    else if o + n > depth then some (0, (o + n - depth).toNat) else none
  return ⟨shades, sum, scale, offset, reads, kept, span, format.toNat, leave, floats, slotReads,
    writes⟩

/-- The execution of a linked command that shades in floating point, as
    `read` gives one that adds words: the header lines, the cell's
    numbers, one frame of words and floating-point numbers for each of
    `height * width` cells, and the exit code. -/
def readFloat (t : Target) (im : Image) (draw : Nat)
    (data : List (Nat × Nat × Nat)) (header : List String) (axes : List Nat)
    (bound draws enter : Nat) (quiet : List Int := []) : Option HaleRaster.Float.Execution := do
  let [height, width] := axes | none
  guard (height > 0 && width > 0 && bound > 0 && bound < 2^63 && draws > 0)
  let a := t.arch im
  let (first, fl) ← start t im (im.start + enter) 4096 {t.initial im with data} t.entryFloats header
  let pins := (List.range a.registers).filterMap fun r =>
    match first.get r with
    | some v => if v ≥ HaleCommand.relocated 0 && v < HaleCommand.resolver 0
        then some (r, v - HaleCommand.relocated 0) else none
    | none => none
  let c ← floatCell a im draw bound draws pins enter quiet
  guard (holds im first c.format decimal)
  guard (pins.all fun (r, _) => c.kept.contains r)
  let initial : State := tidy a {sp := depth, regs := pins.map fun (r, at_) => (r, .image at_)}
  let way ← ways a im.guards enter initial 4096 c.leave initial {}
  let cell : Cell := ⟨[], c.reads, c.kept, c.span, c.format, c.leave, c.floats, c.slotReads,
    some c.writes⟩
  let (last, flLast, frames) ← cells t a im cell way pins enter (height * width) first fl []
  guard ((last.world.phase == .installed || last.world.phase == .ready) &&
    last.world.observed.isNone && !last.world.active)
  let world := {last.world with phase := .printed,
                                observed := some ⟨.signed 0, [], last.world.commits, 0⟩}
  let result ← teardown t im 4096 {last with world} flLast
  let order := drawAt 0 :: List.range a.registers
  -- The draws that compute the same function of their own draw share
  -- one shade.
  let forms := c.shades.eraseDups
  return ⟨header, bound, draws, ← forms.mapM (·.toNum order), c.shades.map forms.idxOf, c.sum,
    ← c.scale.toNum order,
    ← c.offset.toNum order, frames.reverse, result.exitCode⟩

end Native
end HaleRaster
