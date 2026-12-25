import Artifact
open HaleCommand HaleProgram

-- Run a few instructions as a routine of their own.
private def program : Program := ⟨[],[],[],fun _ args _ => [(args,fun _ _ => true)]⟩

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

-- A field of one register put into another, which keeps its other bits:
-- bfxil x0,x1,#4,#4 takes bits 4 to 7 down to bit 0, bfi x0,x1,#4,#4
-- takes the low four bits up to bit 4, and bfi x0,xzr,#0,#8 clears.
private def insert (w : Nat) : Option Nat := do
  let code := [w,0xd65f03c0].flatMap fun w => (List.range 4).map fun k => w / 256^k % 256
  let r := readArm [] ⟨0,code.length,packed 8 code,[]⟩
  let (v,_) ← program.run 16 r (r.read 0 r.start) [(0,some 0xabcd),(1,some 0x5678)] [] 0 {}
  v

example : [0xb3441c20,0xb37c0c20,0xb3401fe0].map insert =
    [some 0xabc7,some 0xab8d,some 0xab00] := by decide +kernel

-- One instruction, or a test and its branch, on RAX.
private def sysWord (code : List Nat) (rax : Nat) : Option Nat := do
  let r := readSys [] ⟨0,code.length,packed 8 code,[]⟩
  let (v,_) ← program.run 16 r (r.read 0 r.start) [(0,some rax)] [] 0 {}
  v

private def orOne (code : List Nat) := code ++ [0x31,0xc0,0xc3,0xb8,1,0,0,0,0xc3]

-- inc eax, dec rax, not eax, and al,7 in both forms, add rax,-13.
example : sysWord [0xff,0xc0,0xc3] (2^32-1) = some 0 := by decide +kernel
example : sysWord [0x48,0xff,0xc8,0xc3] 0 = some (2^64-1) := by decide +kernel
example : sysWord [0xf7,0xd0,0xc3] 5 = some 0xfffffffa := by decide +kernel
example : sysWord [0x24,7,0xc3] 0xabcd = some 0xab05 := by decide +kernel
example : sysWord [0x80,0xe0,7,0xc3] 0xabcd = some 0xab05 := by decide +kernel
example : sysWord [0x48,0x05,0xf3,0xff,0xff,0xff,0xc3] 20 = some 7 := by decide +kernel
example : sysWord [0x48,0xb8,1,2,3,4,5,6,7,8,0xc3] 0 = some 0x0807060504030201 := by decide +kernel
-- The sign of AL, and equality after DEC. The carry INC keeps is not read.
example : [0x7f,0x180].map (sysWord (orOne [0x84,0xc0,0x78,3])) = [some 0,some 1] := by
  decide +kernel
example : [1,2].map (sysWord (orOne [0x48,0xff,0xc8,0x75,3])) = [some 0,some 1] := by
  decide +kernel
example : sysWord (orOne [0x48,0xff,0xc0,0x72,3]) 0 = none := by decide +kernel

-- A caller with words for its callee on the stack: the second arrives,
-- and the caller's own registers and stack are back at its return.
private def linked (order : List Nat) (read : Code → Routine) (caller callee : List Nat) :
    Option Nat := do
  let at_ := 0x1000+caller.length
  let f := read ⟨0x1000,caller.length,packed 8 caller,[]⟩
  let g := read ⟨at_,callee.length,packed 8 callee,[]⟩
  let p : Program := ⟨order,[(at_,g)],[],fun _ args _ => [(args,fun _ _ => true)]⟩
  let (v,_) ← p.run 64 f (f.read 0 f.start) [] [] 0 {}
  v

-- push 9; push 8; push 7; call; add rsp,24; ret.
private def pushes : List Nat := [0x6a,9,0x6a,8,0x6a,7,0xe8,5,0,0,0,0x48,0x83,0xc4,0x18,0xc3]
private def sysLinked := linked [7,6,2,1,8,9,500,501,502] (readSys [0x1010]) pushes

example : sysLinked [0x48,0x8b,0x44,0x24,0x10,0xc3] = some 8 := by decide +kernel
-- The callee writes over its first stack argument: not followed.
example : sysLinked [0x48,0x89,0x44,0x24,0x08,0x48,0x8b,0x44,0x24,0x10,0xc3] = none := by
  decide +kernel

-- sub sp,sp,#32; stp x29,x30,[sp,#16]; mov w8,#8; str x8,[sp,#8]; bl;
-- ldp x29,x30,[sp,#16]; add sp,sp,#32; ret. The callee reads [sp,#8].
private def armLinked (callee : List Nat) :=
  let code (ws : List Nat) := ws.flatMap fun w => (List.range 4).map fun k => w / 256^k % 256
  linked [0,1,2,3,4,5,6,7,500,501,502] (readArm [0x1020])
    (code [0xd10083ff,0xa9017bfd,0x52800108,0xf90007e8,0x94000004,0xa9417bfd,0x910083ff,0xd65f03c0])
    (code callee)

example : armLinked [0xf94007e0,0xd65f03c0] = some 8 := by decide +kernel
-- str x0,[sp,#8] in the callee.
example : armLinked [0xf90007e0,0xf94007e0,0xd65f03c0] = none := by decide +kernel

-- One AArch64 instruction, or a test and its branch, on X0 and X1.
private def armWord (words : List Nat) (x0 x1 : Nat) : Option Nat := do
  let bytes := words.flatMap fun w => (List.range 4).map fun k => w / 256^k % 256
  let r := readArm [] ⟨0,bytes.length,packed 8 bytes,[]⟩
  let (v,_) ← program.run 16 r (r.read 0 r.start) [(0,some x0),(1,some x1)] [] 0 {}
  v

private def armRet : Nat := 0xd65f03c0

-- lsl w0,w0,#16; ubfiz x0,x0,#8,#8; mvn w0,w1.
example : armWord [0x53103c00,armRet] 0xabcd1234 0 = some 0x12340000 := by decide +kernel
example : armWord [0xd3781c00,armRet] 0xabcd1234 0 = some 0x3400 := by decide +kernel
example : armWord [0x2a2103e0,armRet] 0 (2^40+5) = some 0xfffffffa := by decide +kernel
-- add x0,x0,w1,uxtb; add x0,x0,x1,lsr #16.
example : armWord [0x8b210000,armRet] 1 0x1ff = some 0x100 := by decide +kernel
example : armWord [0x8b414000,armRet] 1 0x20000 = some 3 := by decide +kernel
-- cset w0, <condition> after: cmp x0,#8,lsl #12 (gt); cmp x0,x1,lsr #4
-- (eq); adds x2,x0,#1 (hs); adds x2,x0,x1,lsl #1 (eq).
example : [0x8000,0x8001].map (armWord [0xf140201f,0x9a9fd7e0,armRet] · 0) = [some 0,some 1] := by
  decide +kernel
example : [2,3].map (armWord [0xeb41101f,0x9a9f17e0,armRet] · 0x2f) = [some 1,some 0] := by
  decide +kernel
example : [2^64-1,5].map (armWord [0xb1000402,0x9a9f37e0,armRet] · 0) = [some 1,some 0] := by
  decide +kernel
example : [2^64-6,6].map (armWord [0xab010402,0x9a9f17e0,armRet] · 3) = [some 1,some 0] := by
  decide +kernel
-- cmp x0,#4; ccmp x1,#2,#4,ge; cset w0,eq: 1 where x0 < 4 or x1 = 2.
example : [(3,9),(4,2),(4,9)].map (fun p => armWord [0xf100101f,0xfa42a824,0x9a9f17e0,armRet] p.1 p.2) =
    [some 1,some 1,some 0] := by decide +kernel
-- Its order is not followed: cset w0,lt.
example : armWord [0xf100101f,0xfa42a824,0x9a9fa7e0,armRet] 4 2 = none := by decide +kernel
-- sub sp,sp,#32; stp x0,x1,[sp,#8]; str x1,[sp]; ldp x2,x0,[sp];
-- add sp,sp,#32; ret: a pair of data words, read back across two stores.
example : armWord [0xd10083ff,0xa90087e0,0xf90003e1,0xa94003e2,0x910083ff,armRet] 5 6 = some 5 := by
  decide +kernel

-- shr al,4; then on a word of the frame: push rax; movzx eax,byte
-- [rsp]; push [rsp]; imul rax,[rsp].
example : sysWord [0xc0,0xe8,4,0xc3] 0xabcd = some 0xab0c := by decide +kernel
example : sysWord [0x50,0x0f,0xb6,0x04,0x24,0x48,0x83,0xc4,8,0xc3] 0xabcd = some 0xcd := by
  decide +kernel
example : sysWord [0x50,0xff,0x34,0x24,0x48,0x0f,0xaf,0x04,0x24,0x48,0x83,0xc4,16,0xc3] 7 = some 49 := by
  decide +kernel
-- add rax,rax and its zero flag; its carry is not read.
example : [0,2^63,3].map (sysWord (orOne [0x48,0x01,0xc0,0x74,3])) = [some 1,some 1,some 0] := by
  decide +kernel
example : sysWord (orOne [0x48,0x01,0xc0,0x72,3]) 3 = none := by decide +kernel
-- push rbx; push rbx; push rbx; mov ebx,8 before them: a preserved
-- register pushed as an argument arrives too. Its caller's rbx is lost,
-- so this caller may not return: it is run for the call alone.
private def pushed (n : Nat) : Option HaleTrace.Term := do
  let code := [0xe8,3,0,0,0,0xc3]
  let s : HaleTrace.State := {sp := -24, saved := [(-24,.lit 7),(-16,.lit 8),(-8,.lit 9)]}
  let some (Move.next (.emit (.call _ args _) _ _)) := Sys.step [0x1008] ⟨0x1000,6,packed 8 code,[]⟩ 0 s | none
  args[6+n]?

example : pushed 0 = some (.lit 7) ∧ pushed 1 = some (.lit 8) ∧ pushed 2 = some (.lit 9) ∧ pushed 3 = none := by decide +kernel
-- A changed rbx is pushed, and the code after a jump backwards makes an
-- event of the same number before it takes the word off the stack.
-- push rbx; mul rax; mov rbx,rdx; push rbx; jmp L;
-- B: mov eax,1; mul rax; pop rax; pop rbx; ret; L: jmp B.
example : sysWord [0x53,0x48,0xf7,0xe0,0x48,0x89,0xd3,0x53,0xeb,0x0b,0xb8,1,0,0,0,0x48,0xf7,0xe0,
    0x58,0x5b,0xc3,0xeb,0xf3] (2^40) = some (2^16) := by decide +kernel
-- Two words that every source call shares are gone from the call, and the
-- last argument has moved up. Another number of them, or another order,
-- is no such call. Only words that were matched can be read.
private def four : List (Bool × (Option Nat → Bool)) :=
  [(false,(· == some 9)),(true,(· == some 2)),(true,(· == some 5)),(false,(· == some 7))]

example : (List.range 4).map (passed · four [some 9,some 7,some 1]) =
    [[],[],[[some 9,some 7,none]],[]] := by decide +kernel
example : passed 2 four [some 7,some 9] = [] ∧
    passed 0 four [some 9,some 2,some 5,some 7] = [[some 9,some 2,some 5,some 7]] := by decide +kernel
-- The register of a word that is built in may be unset or hold an old word.
example : [none,some 3].map (fun w => passed 0 [(true,(· == some 2)),(false,(· == some 7))] [w,some 7]) =
    [[[none,some 7]],[[none,some 7]]] := by decide +kernel
-- Every source call passes 4 and returns 4. A function with the 4 built
-- in may be called with 5 left in its register. A function that reads the
-- register may not, even if it returns 4: lea rax,[rsi-1]; ret.
private def fixedWord (code : List Nat) (rsi : Nat) : Option Nat := do
  let asks := fun args omitted => (passed omitted [(true,(· == some 4))] args.tail).map fun words =>
    (args.take 1 ++ words,fun v _ => v == some 4)
  let p : Program := ⟨[7,6],[(0,readSys [] ⟨0,code.length,packed 8 code,[]⟩)],[],
    fun _ args _ => ways (asks args) 2 0⟩
  (← p.enter 0 [some 0,some rsi] {}).1

example : fixedWord [0xb8,4,0,0,0,0xc3] 5 = some 4 := by decide +kernel
example : fixedWord [0x48,0x8d,0x46,0xff,0xc3] 5 = none := by decide +kernel
example : fixedWord [0x48,0x89,0xf0,0xc3] 4 = some 4 := by decide +kernel
-- The source calls f(4,4) and f(4,7), and f adds. Only the first word is
-- shared. A linked call that passes 4 and 7 is the second one, whichever
-- comes first in the list. A function with the 4 built in,
-- lea rax,[rsi+4]; ret, may be called with 4 and an old 7 beside it.
private def twoCalls (calls : List (Nat × Nat)) (code : List Nat) (rsi rdx : Nat) : Option Nat := do
  let asks := fun args omitted => calls.flatMap fun (a,b) =>
    (passed omitted [(true,(· == some a)),(false,(· == some b))] args.tail).map fun words =>
      (args.take 1 ++ words,fun v _ => v == some (a+b))
  let p : Program := ⟨[7,6,2],[(0,readSys [] ⟨0,code.length,packed 8 code,[]⟩)],[],
    fun _ args _ => ways (asks args) 3 0⟩
  (← p.enter 0 [some 0,some rsi,some rdx] {}).1

private def bothOrders := [[(4,4),(4,7)],[(4,7),(4,4)]]
example : bothOrders.map (twoCalls · [0x48,0x8d,0x04,0x16,0xc3] 4 7) = [some 11,some 11] := by
  decide +kernel
example : bothOrders.map (twoCalls · [0x48,0x8d,0x46,4,0xc3] 4 7) = [some 8,some 8] := by
  decide +kernel
-- lea rax,[rsi+rdx-3]; ret returns 8 too, and it reads the old 7.
example : bothOrders.map (twoCalls · [0x48,0x8d,0x44,0x16,0xfd,0xc3] 4 7) = [none,none] := by
  decide +kernel
-- f(a,b) = g(b,a,b) and g(x,c,y) = x+c+y, called as f(4,4) and f(4,7).
-- The linked f takes b alone: mov rcx,rsi; push rax; call g; pop rcx; ret.
-- The linked g has the 4 built in: lea rax,[rsi+rcx+4]; ret. An old 7 in
-- RDX reaches both. It makes the first call look like f(4,7), and it is
-- not a word that g may read: lea rax,[rcx+rdx+1]; ret gives 12 as well.
private def nested (calls : List (Nat × Nat)) (g : List Nat) (b : Nat) : Option Nat := do
  let f := [0x48,0x89,0xf1,0x50,0xe8,0xf7,0,0,0,0x59,0xc3]
  let read := fun (words : List (Option Nat)) (r : Nat) =>
    (some 0 :: words,(fun v _ => v == some r : Returns))
  let asks := fun t args omitted => calls.flatMap fun (a,b) =>
    if t == 0 then
      (passed omitted [(true,(· == some a)),(false,(· == some b))] args).map (read · (2*b+a))
    else (passed omitted [(false,(· == some b)),(true,(· == some a)),(false,(· == some b))] args).map
      (read · (2*b+a))
  let p : Program := ⟨[7,6,2,1],[(0,readSys [256] ⟨0,f.length,packed 8 f,[]⟩),
      (256,readSys [0] ⟨256,g.length,packed 8 g,[]⟩)],[],
    fun t args _ => ways (asks t args.tail) 3 0⟩
  (← p.enter 0 [some 0,some b,some 7,none] {}).1

example : bothOrders.map (nested · [0x48,0x8d,0x44,0x0e,4,0xc3] 4) = [some 12,some 12] := by
  decide +kernel
example : bothOrders.map (nested · [0x48,0x8d,0x44,0x0e,4,0xc3] 7) = [some 18,some 18] := by
  decide +kernel
example : bothOrders.map (nested · [0x48,0x8d,0x44,0x11,1,0xc3] 4) = [none,none] := by
  decide +kernel
-- Neither way has all the words of the other, and only the second one
-- computes: f(9,4,7) as [9,old 7,7], or as [9,7] with an old 7 behind it.
-- lea rax,[rsi+rdx]; ret and lea rax,[rsi+rcx]; ret are both that call.
private def eitherPlace (code : List Nat) : Option Nat := do
  let asks := fun args omitted =>
    (passed omitted [(false,(· == some 9)),(true,(· == some 4)),(false,(· == some 7))] args).map
      fun words => (some 0 :: words,fun v _ => v == some 16)
  let p : Program := ⟨[7,6,2,1],[(0,readSys [] ⟨0,code.length,packed 8 code,[]⟩)],[],
    fun _ args _ => ways (asks args.tail) 4 0⟩
  (← p.enter 0 [some 0,some 9,some 7,some 7] {}).1
example : [[0x48,0x8d,0x04,0x16,0xc3],[0x48,0x8d,0x04,0x0e,0xc3]].map eitherPlace =
    [some 16,some 16] := by decide +kernel
-- lea rax,[rdx+rcx+2]; ret needs the words of both.
example : eitherPlace [0x48,0x8d,0x44,0x0a,2,0xc3] = none := by decide +kernel

-- mov rcx,rax; movzx eax,ch; ret reads the second byte. With REX the
-- same number is BPL: mov rbp,rax; movzx eax,bpl.
example : sysWord [0x48,0x89,0xc1,0x0f,0xb6,0xc5,0xc3] 0xabcd12 = some 0xcd := by decide +kernel
example : sysWord [0x55,0x48,0x89,0xc5,0x40,0x0f,0xb6,0xc5,0x5d,0xc3] 0xabcd12 = some 0x12 := by
  decide +kernel

-- push r12; mov r12d,8; mov ecx,1; push 7; push 3; shlx rax,[rsp+r12],rcx;
-- add rsp,16; pop r12; ret. The index is part of the address, and this
-- form is not read. Without the index it shifts the 3.
private def shifted (vex : Nat) : Option Nat :=
  sysWord ([0x41,0x54,0x41,0xbc,8,0,0,0,0xb9,1,0,0,0,0x6a,7,0x6a,3] ++
    [0xc4,vex,0xf1,0xf7,0x04,0x24,0x48,0x83,0xc4,0x10,0x41,0x5c,0xc3]) 0

example : shifted 0xa2 = none ∧ shifted 0xe2 = some 6 := by decide +kernel
-- and al,0x80; js L; mov eax,1; ret; L: mov eax,2; ret. The sign is the
-- byte's, whatever the rest of the register holds. The same for the form
-- that names its register.
example : sysWord [0x24,0x80,0x78,6,0xb8,1,0,0,0,0xc3,0xb8,2,0,0,0,0xc3] 0x100 = some 1 := by decide +kernel
example : sysWord [0x24,0x80,0x78,6,0xb8,1,0,0,0,0xc3,0xb8,2,0,0,0,0xc3] (2^63+0x80) = some 2 := by decide +kernel
example : sysWord [0x80,0xe0,0x80,0x78,6,0xb8,1,0,0,0,0xc3,0xb8,2,0,0,0,0xc3] 0x100 = some 1 := by decide +kernel
example : sysWord [0x80,0xe0,0x80,0x78,6,0xb8,1,0,0,0,0xc3,0xb8,2,0,0,0,0xc3] (2^63+0x80) = some 2 := by decide +kernel
-- mov rdx,rax; mov ecx,3; mulx high,low,rcx, with rax = 2^63+5, so the
-- product is 2^64 + 2^63 + 15. One register for both halves keeps the
-- high one.
example : sysWord [0x48,0x89,0xc2,0xb9,3,0,0,0,0xc4,0xe2,0xf3,0xf6,0xc1,0xc3] (2^63+5) = some 1 := by decide +kernel
example : sysWord [0x48,0x89,0xc2,0xb9,3,0,0,0,0xc4,0xe2,0xf3,0xf6,0xc1,0x48,0x89,0xc8,0xc3] (2^63+5) =
    some (2^63+15) := by decide +kernel
example : sysWord [0x48,0x89,0xc2,0xb9,3,0,0,0,0xc4,0xe2,0xf3,0xf6,0xc9,0x48,0x89,0xc8,0xc3] (2^63+5) =
    some 1 := by decide +kernel
