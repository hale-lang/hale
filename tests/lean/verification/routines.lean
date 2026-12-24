import Artifact
open HaleCommand HaleProgram

-- Run a few instructions as a routine of their own.
private def program : Program := ⟨[],[],[],fun _ _ _ _ _ => true⟩

private def packed (width : Nat) (xs : List Nat) : Nat :=
  xs.foldr (fun x rest => x + 2^width*rest) 0

-- `first`, then a conditional branch: 2 when it is taken, 1 when not.
private def armBranch (first cc x y : Nat) : Option Nat := do
  let words := [first,0x54000060+cc,0xd2800020,0xd65f03c0,0xd2800040,0xd65f03c0]
  let r := readArm [] ⟨0,24,packed 32 words,[]⟩
  let (v,_) ← program.run 64 r (r.read 0 {}) [(1,some x),(2,some y)] [] 0 {}
  v

-- CMP X1,X2 sets carry when it does not borrow: B.CS, B.CC, B.HI, B.LS.
example : [2,3,8,9].map (armBranch 0xeb02003f · 5 3) = [some 2,some 1,some 2,some 1] := by
  decide +kernel
example : [2,3,8,9].map (armBranch 0xeb02003f · 3 5) = [some 1,some 2,some 1,some 2] := by
  decide +kernel
example : [2,3,8,9].map (armBranch 0xeb02003f · 5 5) = [some 2,some 1,some 1,some 2] := by
  decide +kernel
-- TST X1,X1 clears carry. A branch that reads it is not followed.
example : [2,3,8,9].map (armBranch 0xea01003f · 5 0) = [none,none,none,none] := by
  decide +kernel
-- The sign and zero flags after TST: B.EQ, B.NE, B.MI, B.PL, B.GE, B.LT.
example : [0,1,4,5,10,11].map (armBranch 0xea01003f · 0 0) =
    [some 2,some 1,some 1,some 2,some 2,some 1] := by decide +kernel
example : [0,1,4,5,10,11].map (armBranch 0xea01003f · (2^63) 0) =
    [some 1,some 2,some 2,some 1,some 1,some 2] := by decide +kernel

-- ldr w8,[x1], then `second` and a conditional branch: 2 when it is
-- taken, 1 when not. The word in memory is `value`.
private def armLoaded (second cc value : Nat) : Option Nat := do
  let words := [0xb9400028,second,0x54000060+cc,0xd2800020,0xd65f03c0,0xd2800040,0xd65f03c0]
  let r := readArm [] ⟨0,28,packed 32 words,[]⟩
  let (src,h) ← ({} : Heap).alloc (handle 0) 8 8
  let h ← h.store src 8 value
  let (v,_) ← program.run 64 r (r.read 0 {}) [(1,some src)] [] 0 h
  v

-- A half loaded from memory is zero-extended. Compared with one as a
-- whole word, 0x80000001 is not below it and B.LT falls through. As a
-- half it is negative and the branch is taken. SUBS and CMP, to X and
-- to W: subs x9,x8,#1; subs w9,w8,#1; cmp x8,#1; cmp w8,#1.
example : [0xf1000509,0x71000509,0xf100051f,0x7100051f].map (armLoaded · 11 0x80000001) =
    [some 1,some 2,some 1,some 2] := by decide +kernel
-- Where the half is small the two widths agree: 0 is below one, 5 is not.
example : [0xf1000509,0x71000509,0xf100051f,0x7100051f].map (armLoaded · 11 0) =
    [some 2,some 2,some 2,some 2] := by decide +kernel
example : [0xf1000509,0x71000509,0xf100051f,0x7100051f].map (armLoaded · 11 5) =
    [some 1,some 1,some 1,some 1] := by decide +kernel

-- `first` on RDI and RSI, then JE: 0 when it is taken, 1 when not.
private def sysEqual (first : List Nat) (x y : Nat) : Option Nat := do
  let code := first ++ [0x74,0x06,0xb8,1,0,0,0,0xc3,0xb8,0,0,0,0,0xc3]
  let r := readSys [] ⟨0,code.length,packed 8 code,[]⟩
  let (v,_) ← program.run 64 r (r.read 0 {}) [(7,some x),(6,some y)] [] 0 {}
  v

-- AND and OR leave the zero flag of their result, at either width and
-- with a literal or a register: and rdi,1; and edi,1; and rdi,rsi;
-- or rdi,rsi; and edi,esi; or edi,esi.
example : [sysEqual [0x48,0x83,0xe7,0x01] 5 0, sysEqual [0x48,0x83,0xe7,0x01] 4 0] =
    [some 1,some 0] := by decide +kernel
example : [sysEqual [0x83,0xe7,0x01] 5 0, sysEqual [0x83,0xe7,0x01] 4 0] =
    [some 1,some 0] := by decide +kernel
example : [sysEqual [0x48,0x21,0xf7] 5 1, sysEqual [0x48,0x21,0xf7] 4 1] =
    [some 1,some 0] := by decide +kernel
example : [sysEqual [0x48,0x09,0xf7] 0 1, sysEqual [0x48,0x09,0xf7] 0 0] =
    [some 1,some 0] := by decide +kernel
example : [sysEqual [0x21,0xf7] 5 1, sysEqual [0x21,0xf7] 4 1] =
    [some 1,some 0] := by decide +kernel
example : [sysEqual [0x09,0xf7] 0 1, sysEqual [0x09,0xf7] 0 0] =
    [some 1,some 0] := by decide +kernel

-- Fill YMM0 with 11, 12, 13 and 14 from [RSI], run `middle`, store it
-- at [RDI] and return the word at 8*i.
private def ymm (middle : List Nat) (i : Nat) : Option Nat := do
  let code := [0xc5,0xfc,0x10,0x06] ++ middle ++ [0xc5,0xfc,0x11,0x07,0x48,0x8b,0x47,8*i,0xc3]
  let r := readSys [] ⟨0,code.length,packed 8 code,[]⟩
  let (src,h) ← ({} : Heap).alloc (handle 0) 32 8
  let (dst,h) ← h.alloc (handle 0) 32 8
  let h ← h.store src 8 11
  let h ← h.store (src+8) 8 12
  let h ← h.store (src+16) 8 13
  let h ← h.store (src+24) 8 14
  let (v,_) ← program.run 64 r (r.read 0 {}) [(7,some dst),(6,some src)] [] 0 h
  v

private def words (middle : List Nat) := (List.range 4).map (ymm middle)

example : words [] = [some 11,some 12,some 13,some 14] := by decide +kernel
-- VZEROUPPER keeps the low half. VZEROALL keeps nothing.
example : words [0xc5,0xf8,0x77] = [some 11,some 12,some 0,some 0] := by decide +kernel
example : words [0xc5,0xfc,0x77] = [some 0,some 0,some 0,some 0] := by decide +kernel
-- A 128-bit VMOVUPS clears the upper half and the older MOVUPS does not.
example : words [0xc5,0xf8,0x10,0x06] = [some 11,some 12,some 0,some 0] := by decide +kernel
example : words [0x0f,0x10,0x06] = [some 11,some 12,some 13,some 14] := by decide +kernel

-- One register takes two words from memory, then a constant of the image,
-- and is stored: the constant is what arrives. movups xmm0,[rsi]; movaps
-- xmm0,[rip+0xff6]; movups [rdi],xmm0.
private def constant (code : List Nat) (read : Code → Routine) (dst src : Nat) : Option Nat := do
  let r := read ⟨0,code.length,packed 8 code,[(0x1000,16,21+22*2^64)]⟩
  let (a,h) ← ({} : Heap).alloc (handle 0) 16 8
  let (b,h) ← h.alloc (handle 0) 16 8
  let h ← h.store a 8 11
  let h ← h.store (a+8) 8 12
  let (v,_) ← program.run 64 r (r.read 0 {}) [(dst,some b),(src,some a)] [] 0 h
  v

private def sysConstant (i : Nat) : Option Nat :=
  constant [0x0f,0x10,0x06,0x0f,0x28,0x05,0xf6,0x0f,0,0,0x0f,0x11,0x07,0x48,0x8b,0x47,8*i,0xc3]
    (readSys []) 7 6

example : [0,1].map sysConstant = [some 21,some 22] := by decide +kernel

-- ldr q0,[x1]; adrp x8 to the next page; ldr q0,[x8]; str q0,[x0].
private def armConstant (i : Nat) : Option Nat :=
  let words := [0x3dc00020,0xb0000008,0x3dc00100,0x3d800000,0xf9400000+i*1024,0xd65f03c0]
  constant (words.flatMap fun w => (List.range 4).map fun k => w / 256^k % 256) (readArm []) 0 1

example : [0,1].map armConstant = [some 21,some 22] := by decide +kernel
