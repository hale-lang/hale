import Artifact
open HaleTrace HaleTrace.Arrays

/-! Conditions kept as numbers, choices of a word made from another one,
    and an address with an index and no base. `x` and `y` arrive in the
    first two argument registers. The expected words are what an x86-64
    and an ARM64 processor computed from the same bytes, for three pairs:
    equal words, a negative with a positive one, and the reverse. -/

private def answer (i j : Nat) (t : Tree) (x y : W) : Option W :=
  let e : HaleTrace.Env :=
    ⟨fun r => if r = i then x else if r = j then y else 0, fun _ => 0, fun _ => 0⟩
  match t with
  | .ret v => some (v.eval 0 (fun _ => 8) e)
  | _ => none
private def bytes (w : Nat) : List Nat := (List.range 4).map fun i => w / 256^i % 256
private def all (i j : Nat) (t : Tree) : List (Option W) :=
  [answer i j t 5 5, answer i j t 0x8000000100000005 0x3ffffffff,
    answer i j t 0x3ffffffff 0x8000000100000005]
private def sys (code : List Nat) : Tree := followSysV 0 [] [64] (code ++ [0xc3])
private def arm (code : List Nat) : Tree := followARM 0 [] [64] ((code ++ [0xd65f03c0]).flatMap bytes)
private def unread : Tree → Bool
  | .stuck _ => true
  | _ => false

/-! x86-64: `cmp rdi,rsi` and SETcc into a cleared register, or SBB. -/

-- sete
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x94, 0xc0]) =
    [some 1, some 0, some 0] := by decide +kernel
-- setne
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x95, 0xc0]) =
    [some 0, some 1, some 1] := by decide +kernel
-- setl
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x9c, 0xc0]) =
    [some 0, some 1, some 0] := by decide +kernel
-- setge
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x9d, 0xc0]) =
    [some 1, some 0, some 1] := by decide +kernel
-- setle
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x9e, 0xc0]) =
    [some 1, some 1, some 0] := by decide +kernel
-- setg
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x9f, 0xc0]) =
    [some 0, some 0, some 1] := by decide +kernel
-- setb
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x92, 0xc0]) =
    [some 0, some 0, some 1] := by decide +kernel
-- setae
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x93, 0xc0]) =
    [some 1, some 1, some 0] := by decide +kernel
-- setbe
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x96, 0xc0]) =
    [some 1, some 0, some 1] := by decide +kernel
-- seta
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf7, 0x0f, 0x97, 0xc0]) =
    [some 0, some 1, some 0] := by decide +kernel
-- setl r8b
example : all 7 6 (sys [0x45, 0x31, 0xc0, 0x48, 0x39, 0xf7, 0x41, 0x0f, 0x9c, 0xc0, 0x4c, 0x89, 0xc0]) =
    [some 0, some 1, some 0] := by decide +kernel
-- setb then lea
example : all 7 6 (sys [0x31, 0xc9, 0x48, 0x39, 0xf7, 0x0f, 0x92, 0xc1, 0x48, 0x8d, 0x04, 0x8d, 0xff, 0xff, 0xff, 0xff]) =
    [some 18446744073709551615, some 18446744073709551615, some 3] := by decide +kernel
-- lea no base
example : all 7 6 (sys [0x48, 0x8d, 0x04, 0xbd, 0x07, 0x00, 0x00, 0x00]) =
    [some 27, some 17179869211, some 68719476739] := by decide +kernel
-- lea no base far
example : all 7 6 (sys [0x48, 0x8d, 0x04, 0xf5, 0x00, 0xf0, 0xff, 0xff]) =
    [some 18446744073709547560, some 137438949368, some 34359734312] := by decide +kernel
-- cmp then sbb
example : all 7 6 (sys [0x48, 0x39, 0xf7, 0x48, 0x19, 0xc0]) =
    [some 0, some 0, some 18446744073709551615] := by decide +kernel
-- neg by cmp of zero, sbb, or
example : all 7 6 (sys [0x31, 0xc0, 0x48, 0x39, 0xf0, 0x48, 0x19, 0xc0, 0x48, 0x83, 0xc8, 0x05]) =
    [some 18446744073709551615, some 18446744073709551615, some 18446744073709551615] := by decide +kernel
/-! ARM64: `cmp x1,x2` and CSINC, CSINV or CSNEG. -/

-- csinc eq
example : all 1 2 (arm [0xeb02003f, 0x9a820420]) =
    [some 5, some 17179869184, some 9223372041149743110] := by decide +kernel
-- cset w eq
example : all 1 2 (arm [0xeb02003f, 0x1a9f17e0]) =
    [some 1, some 0, some 0] := by decide +kernel
-- csinc ne
example : all 1 2 (arm [0xeb02003f, 0x9a821420]) =
    [some 6, some 9223372041149743109, some 17179869183] := by decide +kernel
-- cset w ne
example : all 1 2 (arm [0xeb02003f, 0x1a9f07e0]) =
    [some 0, some 1, some 1] := by decide +kernel
-- csinc lo
example : all 1 2 (arm [0xeb02003f, 0x9a823420]) =
    [some 6, some 17179869184, some 17179869183] := by decide +kernel
-- cset w lo
example : all 1 2 (arm [0xeb02003f, 0x1a9f27e0]) =
    [some 0, some 0, some 1] := by decide +kernel
-- csinc hs
example : all 1 2 (arm [0xeb02003f, 0x9a822420]) =
    [some 5, some 9223372041149743109, some 9223372041149743110] := by decide +kernel
-- cset w hs
example : all 1 2 (arm [0xeb02003f, 0x1a9f37e0]) =
    [some 1, some 1, some 0] := by decide +kernel
-- csinc ls
example : all 1 2 (arm [0xeb02003f, 0x9a829420]) =
    [some 5, some 17179869184, some 17179869183] := by decide +kernel
-- cset w ls
example : all 1 2 (arm [0xeb02003f, 0x1a9f87e0]) =
    [some 1, some 0, some 1] := by decide +kernel
-- csinc hi
example : all 1 2 (arm [0xeb02003f, 0x9a828420]) =
    [some 6, some 9223372041149743109, some 9223372041149743110] := by decide +kernel
-- cset w hi
example : all 1 2 (arm [0xeb02003f, 0x1a9f97e0]) =
    [some 0, some 1, some 0] := by decide +kernel
-- csinc lt
example : all 1 2 (arm [0xeb02003f, 0x9a82b420]) =
    [some 6, some 9223372041149743109, some 9223372041149743110] := by decide +kernel
-- cset w lt
example : all 1 2 (arm [0xeb02003f, 0x1a9fa7e0]) =
    [some 0, some 1, some 0] := by decide +kernel
-- csinc ge
example : all 1 2 (arm [0xeb02003f, 0x9a82a420]) =
    [some 5, some 17179869184, some 17179869183] := by decide +kernel
-- cset w ge
example : all 1 2 (arm [0xeb02003f, 0x1a9fb7e0]) =
    [some 1, some 0, some 1] := by decide +kernel
-- csinc le
example : all 1 2 (arm [0xeb02003f, 0x9a82d420]) =
    [some 5, some 9223372041149743109, some 9223372041149743110] := by decide +kernel
-- cset w le
example : all 1 2 (arm [0xeb02003f, 0x1a9fc7e0]) =
    [some 1, some 1, some 0] := by decide +kernel
-- csinc gt
example : all 1 2 (arm [0xeb02003f, 0x9a82c420]) =
    [some 6, some 17179869184, some 17179869183] := by decide +kernel
-- cset w gt
example : all 1 2 (arm [0xeb02003f, 0x1a9fd7e0]) =
    [some 0, some 0, some 1] := by decide +kernel
-- csinc x
example : all 1 2 (arm [0xeb02003f, 0x9a81b440]) =
    [some 6, some 17179869183, some 17179869184] := by decide +kernel
-- csinv x
example : all 1 2 (arm [0xeb02003f, 0xda81b040]) =
    [some 18446744073709551610, some 17179869183, some 18446744056529682432] := by decide +kernel
-- csneg x
example : all 1 2 (arm [0xeb02003f, 0xda81b440]) =
    [some 18446744073709551611, some 17179869183, some 18446744056529682433] := by decide +kernel
-- csinc w
example : all 1 2 (arm [0xeb02003f, 0x1a81b440]) =
    [some 6, some 4294967295, some 0] := by decide +kernel
-- csinv w
example : all 1 2 (arm [0xeb02003f, 0x5a81b040]) =
    [some 4294967290, some 4294967295, some 0] := by decide +kernel
-- csneg w
example : all 1 2 (arm [0xeb02003f, 0x5a81b440]) =
    [some 4294967291, some 4294967295, some 1] := by decide +kernel
-- csetm
example : all 1 2 (arm [0xeb02003f, 0xda9fa3e0]) =
    [some 0, some 18446744073709551615, some 0] := by decide +kernel
-- csinv zero
example : all 1 2 (arm [0xeb02003f, 0xda9f0020]) =
    [some 5, some 18446744073709551615, some 18446744073709551615] := by decide +kernel
-- csneg zero
example : all 1 2 (arm [0xeb02003f, 0xda9f0420]) =
    [some 5, some 0, some 0] := by decide +kernel

/-! What is not read. -/

-- cmp rdi,rsi; setl al: RAX held something else above its low byte.
example : unread (sys [0x48,0x39,0xf7, 0x0f,0x9c,0xc0]) = true := by decide +kernel
-- xor eax,eax; cmp rdi,rsi; setl ah: the second byte.
example : unread (sys [0x31,0xc0, 0x48,0x39,0xf7, 0x0f,0x9c,0xc4]) = true := by decide +kernel
-- xor eax,eax; setb al, and test rdi,rdi; setb al: no subtraction's carry.
example : unread (sys [0x31,0xc0, 0x0f,0x92,0xc0]) = true := by decide +kernel
example : unread (sys [0x31,0xc0, 0x48,0x85,0xff, 0x0f,0x92,0xc0]) = true := by decide +kernel
-- xor eax,eax; cmp edi,esi is not read, and neither is the signed order
-- of halves: cmp edi,7; setl al.
example : unread (sys [0x31,0xc0, 0x83,0xff,0x07, 0x0f,0x9c,0xc0]) = true := by decide +kernel
-- test rdi,rdi; sbb rax,rax, and cmp rdi,rsi; sbb rax,rcx.
example : unread (sys [0x48,0x85,0xff, 0x48,0x19,0xc0]) = true := by decide +kernel
example : unread (sys [0x48,0x39,0xf7, 0x48,0x19,0xc8]) = true := by decide +kernel
-- setp al, the parity.
example : unread (sys [0x31,0xc0, 0x48,0x39,0xf7, 0x0f,0x9a,0xc0]) = true := by decide +kernel
-- tst x1,#0x18; csinc x0,x1,x2,lo: no subtraction's carry.
example : unread (arm [0xf27d043f, 0x9a823420]) = true := by decide +kernel
-- cmp x1,x2; csinc x0,x1,x2,mi: the sign alone.
example : unread (arm [0xeb02003f, 0x9a824420]) = true := by decide +kernel
-- cmp w1,#7; csinc x0,x1,x2,lt: the signed order of halves.
example : unread (arm [0x71001c3f, 0x9a82b420]) = true := by decide +kernel

/-! `mov qword [rsi+8], -4` stores the sign-extended word. The bytes are
    those that LLVM's assembler gives for it. -/
example : (match followSysV 0 [] [64] [0x48,0xc7,0x46,0x08,0xfc,0xff,0xff,0xff,0xc3] with
  | .step (.store a 8 (.lit v)) (.ret _) => a == .plus (.arg 6) 8 && v == 2^64 - 4
  | _ => false) = true := by decide +kernel
