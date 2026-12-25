/- Pure integer entry profiles. The code window starts at the linked
   symbol, checked against the effective target in the object reader.
   Registers initially carry only the declared arguments. A missing register,
   stack/memory access, call or unsupported operation rejects the entry.
   Only the ABI return instruction may finish the trace. -/
namespace HaleWord

abbrev Regs := List (Nat × Expr)
private def reg (r : Regs) (i : Nat) : Option Expr := r.lookup i
private def scale (e : Expr) (n : Nat) := Expr.mul e (.lit (BitVec.ofNat 64 (2 ^ n)))
private def zr (r : Regs) (i : Nat) : Option Expr :=
  if i == 31 then some (.lit 0) else reg r i

/-- The low half of a word. A 32-bit operation leaves its result there
    and clears the high half. -/
private def low32 (e : Expr) : Expr := .band e (.lit 0xffffffff)

/-- The immediate of an ARM64 AND, ORR or EOR. The three fields choose
    an element of 2, 4, 8, 16, 32 or 64 bits that is `S+1` ones rotated
    right by `R`, and the element is repeated across the word. `none`
    for the fields that encode no immediate. -/
def bitmask (n immr imms : Nat) : Option Nat :=
  let key := n * 64 + (63 - imms % 64)
  let len := Nat.log2 key
  if key == 0 || len == 0 then none else
  let esize := 2 ^ len
  let s := imms % esize
  let r := immr % esize
  if s == esize - 1 then none else
  let ones := 2 ^ (s + 1) - 1
  let elem := ((ones >>> r) ||| (ones <<< (esize - r))) % 2 ^ esize
  some (elem * ((2 ^ 64 - 1) / (2 ^ esize - 1)))

private def armCond : Nat → Option Cmp
  | 0 => some .eq | 1 => some .ne | 10 => some .ge
  | 11 => some .lt | 12 => some .gt | 13 => some .le
  | _ => none

private def sysCond : Nat → Option Cmp
  | 0x44 => some .eq | 0x45 => some .ne | 0x4c => some .lt
  | 0x4d => some .ge | 0x4e => some .le | 0x4f => some .gt
  | _ => none

/-- ARM64 AAPCS64. Widened, flag-setting, SP and non-LSL forms are
    excluded by the masks. Writes stay in the caller-saved register bank.
    CMP and CMN record the two compared values; MOV, MOVZ, MOVN and CSEL
    keep that record, and every other writer drops it. -/
def a64With (flags : Option (Expr × Expr)) (r : Regs) : List Nat → Option Entry
  | a :: b :: c :: d :: tail => do
    let w := a + 256*b + 65536*c + 16777216*d
    if w == 0xd65f03c0 then return ⟨← reg r 0, [tail.length + 3], 0⟩
    let rd := w % 32
    let rn := (w >>> 5) % 32
    let rm := (w >>> 16) % 32
    let s := (w >>> 10) % 64
    let k := w &&& 0xffc00000
    if w &&& 0xffe0fc1f == 0xeb00001f || w &&& 0xffc0001f == 0xf100001f
        || w &&& 0xffc0001f == 0xb100001f then
      let regCmp := w &&& 0xffe0fc1f == 0xeb00001f
      let negImm := w &&& 0xffc0001f == 0xb100001f
      let imm := (w >>> 10) % 4096
      guard (regCmp || rn != 31)
      guard (!negImm || imm != 0)
      let lhs ← zr r rn
      let rhs ← if regCmp then zr r rm
        else if negImm then pure (Expr.lit (-BitVec.ofNat 64 imm))
        else pure (Expr.lit (BitVec.ofNat 64 imm))
      return (← a64With (some (lhs, rhs)) r tail).atPC (tail.length + 3)
    if w &&& 0xffe00800 == 0x9a800000 then
      guard (rd < 18)
      let (lhs, rhs) ← flags
      let op ← armCond ((w >>> 12) % 16)
      let other ← zr r rm
      -- CSEL and CSINC differ only in the increment on a false condition.
      let alt := if w &&& 0x400 == 0 then other else Expr.add other (.lit 1)
      let val := Expr.pick op lhs rhs (← zr r rn) alt
      return (← a64With flags ((rd, val) :: r) tail).atPC (tail.length + 3)
    guard (rd < 18)
    let keepFlags := w &&& 0xffe0ffe0 == 0xaa0003e0
      || w &&& 0xff800000 == 0xd2800000 || k == 0x52800000
      || w &&& 0xff800000 == 0x92800000 || k == 0x12800000
    let result ←
      if k == 0xd3400000 && (w >>> 16) % 64 == (s+1) % 64 then do
        -- UBFM Xd,Xn,#immr,#imms in the LSL alias.
        pure (scale (← zr r rn) (63-s))
      else if w &&& 0xfffffc00 == 0x927ff400 then
        -- AND Xd,Xn with N=1, immr=63 and imms=61.
        pure (Expr.band (← zr r rn) (.lit 0x7ffffffffffffffe))
      else if k == 0x91000000 || k == 0xd1000000 then do
        guard (rn != 31)
        let x ← reg r rn
        let n := Expr.lit (BitVec.ofNat 64 ((w >>> 10) % 4096))
        pure (if k == 0x91000000 then Expr.add x n else Expr.sub x n)
      else if w &&& 0xffe00000 == 0x8b000000 || w &&& 0xffe00000 == 0xcb000000 then do
        let x ← zr r rn
        let y := scale (← zr r rm) s
        pure (if k == 0x8b000000 then Expr.add x y else Expr.sub x y)
      else if w &&& 0xffe00000 == 0x9b000000 then do
        -- MADD / MSUB, including MUL with XZR as accumulator.
        let prod := Expr.mul (← zr r rn) (← zr r rm)
        let acc ← zr r ((w >>> 10) % 32)
        pure (if w &&& 0x8000 == 0 then Expr.add prod acc else Expr.sub acc prod)
      else if w &&& 0xffe0ffe0 == 0xaa0003e0 then zr r rm
      -- MOVZ Wd clears the upper word. For this encoding the high
      -- shift bit must be clear (only shifts 0 and 16 are defined).
      else if w &&& 0xff800000 == 0xd2800000 || k == 0x52800000 then
        pure (Expr.lit (BitVec.ofNat 64 (((w >>> 5) % 65536) <<< (16 * ((w >>> 21) % 4)))))
      else if w &&& 0xff800000 == 0x92800000 then
        pure (Expr.lit (~~~ (BitVec.ofNat 64 (((w >>> 5) % 65536) <<< (16 * ((w >>> 21) % 4))))))
      else if k == 0x12800000 then
        pure (Expr.lit (BitVec.ofNat 64 ((2 ^ 32 - 1) - ((w >>> 5) % 65536))))
      else if w &&& 0x1f800000 == 0x12000000 && (w >>> 29) % 4 != 3 then do
        -- AND, ORR and EOR with a bitmask immediate, on a whole word or
        -- on its low half. The flag-setting form is not read.
        let wide := w >>> 31 == 1
        let n := (w >>> 22) % 2
        guard (wide || n == 0)
        let mask ← bitmask n ((w >>> 16) % 64) s
        let m := Expr.lit (BitVec.ofNat 64 (if wide then mask else mask % 2 ^ 32))
        let x ← zr r rn
        let v := match (w >>> 29) % 4 with
          | 0 => Expr.band x m
          | 1 => Expr.bor x m
          | _ => Expr.bxor x m
        pure (if wide then v else low32 v)
      else if w &&& 0x1f000000 == 0x0a000000 && (w >>> 29) % 4 != 3 then do
        -- AND, ORR, EOR and BIC, ORN, EON, which complement the second
        -- operand, of a register shifted left or right by a constant.
        -- An arithmetic shift, a rotation and the flag-setting forms
        -- are not read.
        let wide := w >>> 31 == 1
        guard ((w >>> 22) % 4 < 2 && (wide || s < 32))
        let x ← zr r rn
        let y ← zr r rm
        let y := if wide then y else low32 y
        let y := if s == 0 then y
          else if (w >>> 22) % 4 == 1 then Expr.shr y s
          else if wide then Expr.shl y s else low32 (.shl y s)
        let y := if (w >>> 21) % 2 == 1 then Expr.bxor y (.lit (-1)) else y
        let v := match (w >>> 29) % 4 with
          | 0 => Expr.band x y
          | 1 => Expr.bor x y
          | _ => Expr.bxor x y
        pure (if wide then v else low32 v)
      else if w &&& 0x1f800000 == 0x13000000 && ((w >>> 29) % 4 == 1 || (w >>> 29) % 4 == 2) then do
        -- BFM and UBFM: a field of the source moved to the low end, or
        -- its low bits moved up. UBFM clears the rest of the
        -- destination and BFM keeps it. The 32-bit forms work in the
        -- low half and clear the high half. SBFM, which extends a
        -- sign, is not read.
        let wide := w >>> 31 == 1
        let size := if wide then 64 else 32
        let immr := (w >>> 16) % 64
        guard ((w >>> 22) % 2 == (if wide then 1 else 0) && immr < size && s < size)
        let src ← zr r rn
        let src := if wide then src else low32 src
        let width := if s >= immr then s - immr + 1 else s + 1
        let low := if s >= immr then 0 else size - immr
        let field := Expr.band (if s >= immr && immr != 0 then .shr src immr else src)
          (.lit (BitVec.ofNat 64 (2 ^ width - 1)))
        let placed := if low == 0 then field else Expr.shl field low
        if (w >>> 29) % 4 == 2 then pure placed
        else
          let dst ← reg r rd
          let hole := Expr.lit (BitVec.ofNat 64 ((2 ^ size - 1) - (2 ^ width - 1) * 2 ^ low))
          pure (Expr.bor (.band dst hole) placed)
      else none
    (a64With (if keepFlags then flags else none) ((rd,result) :: r) tail).map (·.atPC (tail.length + 3))
  | _ => none

def a64 (r : Regs) : List Nat → Option Entry := a64With none r

private def signed8 (b : Nat) : Expr :=
  .lit (if b < 128 then BitVec.ofNat 64 b else -BitVec.ofNat 64 (256 - b))

/-- A 32-bit register-to-register instruction without a prefix: the
    destination, what it holds after, and whether the recorded
    comparison survives. MOV copies the low half. AND, OR and XOR work
    on the low halves, and the low half of the 64-bit result is the
    32-bit result. -/
private def alu32 (r : Regs) (op m : Nat) : Option (Nat × Expr × Bool) := do
  guard (m >= 0xc0)
  let field := (m >>> 3) % 8
  let rm := m % 8
  let (dst, src) := if op &&& 2 == 0 then (rm, field) else (field, rm)
  let y ← reg r src
  match op with
  | 0x89 | 0x8b => some (dst, low32 y, true)
  | 0x21 | 0x23 => do pure (dst, low32 (.band (← reg r dst) y), false)
  | 0x09 | 0x0b => do pure (dst, low32 (.bor (← reg r dst) y), false)
  | 0x31 | 0x33 => do pure (dst, low32 (.bxor (← reg r dst) y), false)
  | _ => none

/-- SysV x86-64. Only the register form of ALU instructions and the
    address computation of LEA are admitted. LEA does not dereference.
    CMP and TEST record the two compared values. MOV and LEA keep that
    record, every other writer drops it, and CMOVcc needs it. The
    compiler may therefore schedule moves between a comparison and its
    conditional move without changing what is checked. -/
def x64With (saved : List Nat) (flags : Option (Expr × Expr)) (r : Regs) : List Nat → Option Entry
  | 0xc3 :: rest => do return ⟨← reg r 0, [rest.length], 0⟩
  | 0x48 :: 0x83 :: m :: imm :: tail => do
    if m >= 0xf8 then
      -- CMP r64,signext(imm8).
      let cmp := (← reg r (m%8),signed8 imm)
      (x64With saved (some cmp) r tail).map (·.atPC (tail.length + 3))
    else
      -- ADD, OR, AND and SUB r64 with a sign-extended imm8.
      guard ((m >= 0xc0 && m < 0xd0) || (m >= 0xe0 && m < 0xf0))
      let dst := m % 8
      guard ([0,1,2,6,7].contains dst || saved.contains dst)
      let x ← reg r dst
      let v := if m < 0xc8 then Expr.add x (signed8 imm)
        else if m < 0xd0 then Expr.bor x (signed8 imm)
        else if m < 0xe8 then Expr.band x (signed8 imm)
        else Expr.sub x (signed8 imm)
      (x64With saved none ((dst,v) :: r) tail).map (·.atPC (tail.length + 3))
  | 0x48 :: 0xc7 :: m :: a :: b :: c :: d :: tail => do
    -- MOV r64,signext(imm32) leaves the flags intact.
    guard (m >= 0xc0 && m < 0xc8)
    let dst := m % 8
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    let lit := Expr.lit ((BitVec.ofNat 32 (a + 256*b + 65536*c + 16777216*d)).signExtend 64)
    (x64With saved flags ((dst,lit) :: r) tail).map (·.atPC (tail.length + 6))
  | 0x83 :: m :: imm :: tail => do
    -- OR and AND r32 with a sign-extended imm8. The low half of the
    -- 64-bit result is the 32-bit result, and the high half is cleared.
    guard (m >= 0xc8 && m < 0xd0 || m >= 0xe0 && m < 0xe8)
    let dst := m % 8
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    let x ← reg r dst
    let v := if m < 0xd0 then Expr.bor x (signed8 imm) else Expr.band x (signed8 imm)
    (x64With saved none ((dst,low32 v) :: r) tail).map (·.atPC (tail.length + 2))
  | 0x48 :: 0xba :: a :: b :: c :: d :: e :: f :: g :: h :: tail => do
    let lo := a + 256*b + 65536*c + 16777216*d
    let hi := e + 256*f + 65536*g + 16777216*h
    let lit := Expr.lit (BitVec.ofNat 64 (lo + 4294967296*hi))
    (x64With saved flags ((2,lit)::r) tail).map (·.atPC (tail.length+9))
  | 0x48 :: 0x85 :: m :: tail => do
    -- TEST x,x clears OF and sets SF/ZF from x. Only the signed and
    -- equality conditions in sysCond can consume these flags.
    guard (m >= 192 && m%8 == (m >>> 3)%8)
    let cmp := (← reg r (m%8),Expr.lit 0)
    (x64With saved (some cmp) r tail).map (·.atPC (tail.length + 2))
  | 0x48 :: 0x39 :: m :: tail => do
    guard (m >= 192)
    let cmp := (← reg r (m%8),← reg r ((m >>> 3)%8))
    (x64With saved (some cmp) r tail).map (·.atPC (tail.length + 2))
  | rex :: 0x8d :: m :: sib :: tail => do
    guard (rex >= 0x48 && rex < 0x50)
    let dst := (m >>> 3) % 8 + 8 * ((rex >>> 2) % 2)
    guard ([0,1,2,6,7,8,9,10,11].contains dst || saved.contains dst)
    let mode := m >>> 6
    if m % 8 != 4 then
      -- Without a SIB byte, the next byte is the displacement.
      let base ← reg r (m % 8 + 8 * (rex % 2))
      if mode == 1 then
        (x64With saved flags ((dst,.add base (signed8 sib)) :: r) tail).map (·.atPC (tail.length + 3))
      else
        guard (mode == 2)
        match tail with
        | b :: c :: d :: rest =>
          let imm := (BitVec.ofNat 32 (sib + 256*b + 65536*c + 16777216*d)).signExtend 64
          (x64With saved flags ((dst,.add base (.lit imm)) :: r) rest).map (·.atPC (rest.length + 6))
        | _ => none
    else
      guard (mode == 0 || mode == 1)
      let base := sib % 8 + 8 * (rex % 2)
      let idx := (sib >>> 3) % 8 + 8 * ((rex >>> 1) % 2)
      guard (idx != 4 && (sib % 8 != 5 || mode == 1))
      let e := Expr.add (← reg r base) (scale (← reg r idx) (sib >>> 6))
      if mode == 0 then (x64With saved flags ((dst,e) :: r) tail).map (·.atPC (tail.length + 3))
      else
        match tail with
        | imm :: rest => (x64With saved flags ((dst,.add e (signed8 imm)) :: r) rest).map (·.atPC (rest.length + 4))
        | _ => none
  | 0x48 :: 0x6b :: m :: imm :: tail => do
    guard (m >= 0xc0 && m < 0xc8)
    let e ← reg r (m % 8)
    (x64With saved none ((0,.mul e (signed8 imm)) :: r) tail).map (·.atPC (tail.length + 3))
  | 0x48 :: 0xc1 :: 0xe0 :: n :: tail => do
    let x ← reg r 0
    (x64With saved none ((0,scale x (n % 64)) :: r) tail).map (·.atPC (tail.length + 3))
  | 0x48 :: 0xd1 :: 0xe0 :: tail => do
    let x ← reg r 0
    (x64With saved none ((0,scale x 1) :: r) tail).map (·.atPC (tail.length + 2))
  | rex :: 0x0f :: 0xaf :: m :: tail => do
    guard (rex >= 0x48 && rex < 0x50 && m >= 0xc0)
    let dst := (m >>> 3) % 8 + 8 * ((rex >>> 2) % 2)
    let src := m % 8 + 8 * (rex % 2)
    guard ([0,1,2,6,7,8,9,10,11].contains dst || saved.contains dst)
    let prod := Expr.mul (← reg r dst) (← reg r src)
    (x64With saved none ((dst,prod) :: r) tail).map (·.atPC (tail.length + 3))
  | 0x48 :: 0x0f :: cc :: k :: tail => do
    -- CMOVcc r64,r64 reads the recorded comparison and keeps it.
    guard (k >= 192)
    let dst := (k >>> 3)%8
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    let (a,b) ← flags
    let val := Expr.pick (← sysCond cc) a b (← reg r (k%8)) (← reg r dst)
    (x64With saved flags ((dst,val)::r) tail).map (·.atPC (tail.length + 3))
  | 0x48 :: 0xf7 :: 0xd8 :: tail => do
    -- NEG RAX wraps, including at the signed minimum.
    let neg := Expr.sub (.lit 0) (← reg r 0)
    (x64With saved none ((0,neg) :: r) tail).map (·.atPC (tail.length+2))
  | 0x31 :: 0xc0 :: tail => (x64With saved none ((0,.lit 0) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x0f :: 0xb7 :: m :: tail => do
    -- MOVZX r32,r16 keeps the low sixteen bits and leaves the flags.
    guard (m >= 0xc0)
    let dst := (m >>> 3) % 8
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    let v := Expr.band (← reg r (m % 8)) (.lit 0xffff)
    (x64With saved flags ((dst,v) :: r) tail).map (·.atPC (tail.length + 2))
  | 0xc1 :: m :: n :: tail => do
    -- SHL and SHR r32,imm8. The count is taken modulo 32, and a count
    -- of zero, which leaves the register and the flags, is not read.
    guard (m >= 0xe0 && m < 0xf0 && n % 32 != 0)
    let dst := m % 8
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    let x ← reg r dst
    let v := if m < 0xe8 then low32 (.shl x (n % 32)) else Expr.shr (low32 x) (n % 32)
    (x64With saved none ((dst,v) :: r) tail).map (·.atPC (tail.length + 2))
  | 0xf7 :: m :: tail => do
    -- NOT r32 inverts the low half and leaves the flags.
    guard (m >= 0xd0 && m < 0xd8)
    let dst := m % 8
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    let v := low32 (.bxor (← reg r dst) (.lit 0xffffffff))
    (x64With saved flags ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  -- MOV, AND, OR and XOR r32,r32, in both directions.
  | 0x89 :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x89 m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x8b :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x8b m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x21 :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x21 m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x23 :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x23 m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x09 :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x09 m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x0b :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x0b m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x31 :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x31 m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | 0x33 :: m :: tail => do
    let (dst, v, keep) ← alu32 r 0x33 m
    guard ([0,1,2,6,7].contains dst || saved.contains dst)
    (x64With saved (if keep then flags else none) ((dst,v) :: r) tail).map (·.atPC (tail.length + 1))
  | rex :: op :: m :: tail => do
    if rex >= 0xb8 && rex < 0xc0 then
      -- MOV r32,imm32 zero-extends and leaves the flags intact.
      match tail with
      | c :: d :: rest =>
        let dst := rex-0xb8
        guard ([0,1,2,6,7].contains dst || saved.contains dst)
        let e := Expr.lit (BitVec.ofNat 64 (op + 256*m + 65536*c + 16777216*d))
        (x64With saved flags ((dst,e) :: r) rest).map (·.atPC (rest.length + 4))
      | _ => none
    else
      guard (rex >= 0x48 && rex < 0x50 && m >= 0xc0)
      let field := (m >>> 3) % 8 + 8 * ((rex >>> 2) % 2)
      let rm := m % 8 + 8 * (rex % 2)
      let (dst,src) := if op &&& 2 == 0 then (rm,field) else (field,rm)
      guard ([0,1,2,6,7,8,9,10,11].contains dst || saved.contains dst)
      let y ← reg r src
      let v ← match op with
        | 0x89 | 0x8b => some y
        | 0x01 | 0x03 => do pure (Expr.add (← reg r dst) y)
        | 0x21 | 0x23 => do pure (Expr.band (← reg r dst) y)
        | 0x09 | 0x0b => do pure (Expr.bor (← reg r dst) y)
        | 0x31 | 0x33 => do pure (Expr.bxor (← reg r dst) y)
        | 0x29 | 0x2b => do pure (Expr.sub (← reg r dst) y)
        | _ => none
      let kept := if op == 0x89 || op == 0x8b then flags else none
      (x64With saved kept ((dst,v) :: r) tail).map (·.atPC (tail.length + 2))
  | _ => none

def x64 := x64With [] none

/-- A Hale call reserves the first argument register for __caller_arena.
    Deliberately omit it from the word environment. A read from that
    register before a write cannot supply a user value or prove purity. -/
def haleARM (arity : Nat) (bytes : List Nat) : Option Entry := do
  guard (arity ≤ 7)
  a64 ((List.range arity).map fun i => (i+1,Expr.input i)) bytes

def haleSysV (arity : Nat) (bytes : List Nat) : Option Entry := do
  guard (arity ≤ 5)
  x64 ([(6,.input 0),(2,.input 1),(1,.input 2),(8,.input 3),(9,.input 4)].take arity) bytes
end HaleWord
