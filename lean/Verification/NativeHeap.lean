/- Decode actual method bodies. The receiver register is reserved
   throughout, so arithmetic cannot change the base or consume a pointer. -/
namespace HaleWord

private def armHeap (r : Regs) (m : Cells) (flags : Option (Expr × Expr)) :
    List Nat → Update
  | a::b::c::d::tail => do
    let w := a + 256*b + 65536*c + 16777216*d
    if w == 0xd65f03c0 then return m.values
    let rd := w%32
    let rn := (w >>> 5)%32
    let rm := (w >>> 16)%32
    let off := ((w >>> 10)%4096)*8
    if w &&& 0xfffffff0 == 0x54000040 then
      -- B.cond +8 skips one STR. Both arms join at the next PC.
      let a'::b'::c'::d'::rest := tail | none
      let v := a'+256*b'+65536*c'+16777216*d'
      guard (v &&& 0xffc003e0 == 0xf9000000)
      let target := ((v >>> 10)%4096)*8
      let (x,y) ← flags
      let e := Expr.pick (← armCond (w%16)) x y (← m.load target) (← zr r (v%32))
      armHeap r (← m.store target e) flags rest
    else if w &&& 0xffc003e0 == 0xa9000000 then
      -- STP Xt, Xt2, [X0, #imm]. Exclude writeback and negative
      -- displacements. Each half must address a distinct user field.
      let i := (w >>> 15)%128
      guard (i < 64)
      let left ← m.store (8*i) (← zr r rd)
      let both ← left.store (8*i+8) (← zr r ((w >>> 10)%32))
      armHeap r both flags tail
    else if w &&& 0xffc003e0 == 0xf9000000 then
      armHeap r (← m.store off (← zr r rd)) flags tail
    else if w &&& 0xffe0fc1f == 0xeb00001f then
      armHeap r m (some (← zr r rn, ← zr r rm)) tail
    else
      guard (rd > 0 && rd < 18)
      let e ←
        if w &&& 0xffc003e0 == 0xf9400000 then m.load off
        else if w &&& 0xffe0fc00 == 0x8aa0fc00 && rn == rm then
          pure (Expr.clip (← zr r rn))
        else if w &&& 0xffe00c00 == 0x9a800000 then do
          let (x,y) ← flags
          pure (Expr.pick (← armCond ((w >>> 12)%16)) x y (← zr r rn) (← zr r rm))
        else if w &&& 0xffe0fc00 == 0x8b000000 then pure (Expr.add (← zr r rn) (← zr r rm))
        else if w &&& 0xffe0fc00 == 0xcb000000 then pure (Expr.sub (← zr r rn) (← zr r rm))
        else if w &&& 0xffc00000 == 0x91000000 then
          pure (Expr.add (← reg r rn) (.lit (BitVec.ofNat 64 ((w >>> 10)%4096))))
        else if w &&& 0xffe00000 == 0x52800000 then
          pure (Expr.lit (BitVec.ofNat 64 ((w >>> 5)%65536)))
        else none
      armHeap ((rd,e)::r) m flags tail
  | _ => none

def updateARM (offs : List Nat) (arity : Nat) (bs : List Nat) : Update := do
  guard (arity ≤ 7)
  armHeap ((List.range arity).map fun i => (i+1,Expr.input (offs.length+i)))
    (← Cells.initial offs) none bs

private def sysHeap (r : Regs) (m : Cells) (flags : Option (Expr × Expr)) :
    List Nat → Update
  | 0xc3::_ => some m.values
  | 0x48::0x89::0xf0::0x48::0xc1::0xf8::0x3f::0xc4::0xe2::0xf8::0xf2::0xc6::tail => do
    -- MOV RSI,RAX. SAR 63,RAX. ANDN RSI,RAX,RAX.
    sysHeap ((0, .clip (← reg r 6))::r) m none tail
  | 0x48::0xc7::0x47::off::a::b::c::d::tail => do
    guard (off < 128)
    let n := BitVec.ofNat 32 (a+256*b+65536*c+16777216*d)
    sysHeap r (← m.store off (.lit (n.signExtend 64))) flags tail
  | 0x31::0xc0::tail =>
    -- XOR EAX,EAX clears RAX and leaves no comparison to consume.
    sysHeap ((0,.lit 0)::r) m none tail
  | 0x48::0x85::k::tail => do
    -- TEST x,x clears OF and sets SF/ZF from x, as a comparison
    -- with zero does for the conditions in sysCond.
    guard (k ≥ 192 && k%8 == (k >>> 3)%8)
    sysHeap r m (some (← reg r (k%8),.lit 0)) tail
  | 0x48::0x0f::cc::k::tail => do
    let dst := (k >>> 3)%8
    guard (k ≥ 192 && [0,1,2,6].contains dst)
    let (a,b) ← flags
    let e := Expr.pick (← sysCond cc) a b (← reg r (k%8)) (← reg r dst)
    sysHeap ((dst,e)::r) m flags tail
  | 0x48::0x39::k::off::cc::4::0x48::0x89::dst::target::tail => do
    -- CMP r/m64,r64 followed by short Jcc over one receiver store.
    guard (k &&& 0xc7 == 0x47 && dst &&& 0xc7 == 0x47 && off < 128 &&
      target < 128 && cc >= 0x70 && cc < 0x80)
    let x ← m.load off
    let y ← reg r ((k >>> 3)%8)
    let e := Expr.pick (← sysCond (cc-0x30)) x y (← m.load target) (← reg r ((dst >>> 3)%8))
    sysHeap r (← m.store target e) (some (x,y)) tail
  | 0x48::0x39::k::tail => do
    guard (k ≥ 192)
    sysHeap r m (some (← reg r (k%8), ← reg r ((k >>> 3)%8))) tail
  | 0x48::op::k::off::tail => do
    guard (k &&& 0xc7 == 0x47 && off < 128)
    let i := (k >>> 3)%8
    if op == 0x8b then
      guard ([0,1,2,6].contains i)
      sysHeap ((i,← m.load off)::r) m flags tail
    else
      let v ← reg r i
      let e ← match op with
        | 0x89 => pure v
        | 0x01 => pure (Expr.add (← m.load off) v)
        | 0x29 => pure (Expr.sub (← m.load off) v)
        | _ => none
      sysHeap r (← m.store off e) (if op == 0x89 then flags else none) tail
  | _ => none

def updateSysV (offs : List Nat) (arity : Nat) (bs : List Nat) : Update := do
  guard (arity ≤ 5)
  let r := ([6,2,1,8,9].take arity).zipIdx.map fun (reg,i) => (reg,Expr.input (offs.length+i))
  sysHeap r (← Cells.initial offs) none bs
end HaleWord
