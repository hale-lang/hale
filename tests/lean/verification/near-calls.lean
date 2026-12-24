import Artifact

open HaleWord
set_option maxHeartbeats 6000000

/-! A direct call to a function of the same image is followed into the
callee and back. The tree is then of the two functions together and has
no call event in it, so the entry is read as a plain one. -/

private def word (w : Nat) : List Nat :=
  [w % 256, (w >>> 8) % 256, (w >>> 16) % 256, (w >>> 24) % 256]

-- ARM64. At 0: add x0,x0,#1; ret. At 8: stp x29,x30,[sp,#-16]!; mov x0,x1; bl 0;
-- and x0,x0,#0xffff; ldp x29,x30,[sp],#16; ret.
private def armPair : List Nat :=
  word 0x91000400 ++ word 0xd65f03c0 ++ word 0xa9bf7bfd ++ word 0xaa0103e0 ++ word 0x97fffffc ++
  word 0x92403c00 ++ word 0xa8c17bfd ++ word 0xd65f03c0
private def armCall : Option Expr := HaleTrace.plain [1] (HaleTrace.readARMNear 4096 [4096] [] armPair 8)
example : [5, 0xffff, 0x12345].map (fun x => run armCall [x]) = [some 6, some 0, some 0x2346] := by
  decide +kernel
-- What the check gives is the obligation: no event on any run.
example : HaleTrace.Pure 31 [1] (HaleTrace.readARMNear 4096 [4096] [] armPair 8) (run armCall) :=
  HaleTrace.plain_checked (by decide +kernel) 31
-- Without the callee named, the call is an event and the entry is not a plain one.
example : HaleTrace.plain [1] (HaleTrace.readARMNear 4096 [] [] armPair 8) = none := by decide +kernel

-- x86-64. At 0: mov rax,rdi; ret. At 4: push rax; mov rdi,rsi; call 0; pop rcx; ret.
private def sysPair : List Nat :=
  [0x48,0x89,0xf8, 0xc3, 0x50, 0x48,0x89,0xf7, 0xe8,0xf3,0xff,0xff,0xff, 0x59, 0xc3]
private def sysCall : Option Expr := HaleTrace.plain [6] (HaleTrace.readSysVNear 4096 [4096] [] sysPair 4)
example : [5, 7].map (fun x => run sysCall [x]) = [some 5, some 7] := by decide +kernel
example : HaleTrace.plain [6] (HaleTrace.readSysVNear 4096 [] [] sysPair 4) = none := by decide +kernel
-- A callee that calls itself runs out of steps and is not read.
example : HaleTrace.plain [6] (HaleTrace.readSysVNear 4096 [4096] []
    [0xe8,0xfb,0xff,0xff,0xff, 0xc3] 0) = none := by decide +kernel

/-! A callee that changes where it returns to does not come back as an
ordinary return. The reading goes where the slot or X30 now points, if
that is in the code, and stops otherwise. -/

-- x86-64. At 0: mov qword [rsp],0; ret, which writes over its return
-- slot. At 9: push rax; call 0; pop rcx; ret.
example : HaleTrace.plain [6] (HaleTrace.readSysVNear 4096 [4096] []
    [0x48,0xc7,0x04,0x24,0,0,0,0, 0xc3, 0x50, 0xe8,0xf1,0xff,0xff,0xff, 0x59, 0xc3] 9) = none := by
  decide +kernel
-- ARM64. The callee adds one to X30 and returns, to an address that is
-- no multiple of four. The caller has a byte of padding after its call,
-- so that the bytes from there on are the mask, the restore and the
-- return it would go on with. The processor cannot fetch there, and
-- nothing is read: the pair is not a plain entry. With the padding and
-- an aligned return it is the masked argument, as above.
example : HaleTrace.plain [1] (HaleTrace.readARMNear 4096 [4096] []
    (word 0x910007de ++ word 0xd65f03c0 ++ word 0xa9bf7bfd ++ word 0xaa0103e0 ++ word 0x97fffffc ++
     [0] ++ word 0x92403c00 ++ word 0xa8c17bfd ++ word 0xd65f03c0) 8) = none := by decide +kernel
-- A window that does not start at a multiple of four is not read either.
example : HaleTrace.plain [1] (HaleTrace.readARMNear 4097 [4097] [] armPair 8) = none := by
  decide +kernel
-- ARM64. At 0: mov x30,x1; ret, which returns through an argument. At
-- 8: stp x29,x30,[sp,#-16]!; bl 0; ldp x29,x30,[sp],#16; ret.
example : HaleTrace.plain [1] (HaleTrace.readARMNear 4096 [4096] []
    (word 0xaa0103fe ++ word 0xd65f03c0 ++ word 0xa9bf7bfd ++ word 0x97fffffd ++
     word 0xa8c17bfd ++ word 0xd65f03c0) 8) = none := by decide +kernel

/-! A table in the read-only data. The code is a length table of a
DEFLATE decoder (RFC 1951, section 3.2.5) as a compiler builds it for
ARM64: a function that returns a packed word for a length code, with
two tables of seven words each and each load behind an unsigned bound
on its index, and a second function that calls it and keeps the low
sixteen bits. Read together, with the tables' bytes beside the code,
the pair makes no event and returns the base length for each of the
512 values of the nine bits it reads. -/

private def packed : List Nat :=
  word 0x92402008 ++ word 0xd1047909 ++ word 0xb100753f ++ word 0x54000062 ++ word 0xd2800000 ++
  word 0xd65f03c0 ++ word 0xf104411f ++ word 0x54000128 ++ word 0xf1042509 ++ word 0x54000202 ++
  word 0xd1040509 ++ word 0xd103f908 ++ word 0x5280014a ++ word 0xf1001d3f ++ word 0x9a8a3100 ++
  word 0xd65f03c0 ++ word 0xf1046509 ++ word 0x540001c2 ++ word 0xd1044508 ++ word 0xf1001d1f ++
  word 0x54000242 ++ word 0x900017c9 ++ word 0x9100e129 ++ word 0xf8687920 ++ word 0xd65f03c0 ++
  word 0xf1001d3f ++ word 0x540001e2 ++ word 0x900017c8 ++ word 0x91000108 ++ word 0xf8697900 ++
  word 0xd65f03c0 ++ word 0x52802048 ++ word 0x5280106a ++ word 0x72a03eaa ++ word 0xaa09154a ++
  word 0xf100113f ++ word 0x9a883140 ++ word 0xd65f03c0 ++ word 0x52800e60 ++ word 0x72a01e80 ++
  word 0xd65f03c0 ++ word 0x528003e0 ++ word 0x72a00640 ++ word 0xd65f03c0
-- stp x29,x30,[sp,#-16]!; mov x0,x1; bl packed; and x0,x0,#0xffff; ldp; ret, placed after it.
private def unpack : List Nat :=
  word 0xa9bf7bfd ++ word 0xaa0103e0 ++ word 0x97ffffd2 ++ word 0x92403c00 ++ word 0xa8c17bfd ++
  word 0xd65f03c0
private def lengthTables : List (Int × Nat × Nat) :=
  [(4298080256, 112, 0x0000000000f400630000000000f400530000000000f40043000000000073003b0000000000730033000000000073002b0000000000730023000000000032001b000000000032001700000000003200130000000000110011000000000011000f000000000011000d000000000011000b)]
private def unpackedBase : Option Expr :=
  HaleTrace.plain [1] (HaleTrace.readARMNear 4294969344 [4294969344] lengthTables (packed ++ unpack) 176)

/-- The base length for a length code, from the table of the RFC. -/
private def rfcBase (c : Nat) : Nat :=
  if c < 257 || c > 285 then 0
  else if c ≤ 264 then c - 254
  else if c == 285 then 258
  else
    let extra := (c - 261) / 4
    3 + 2 ^ (extra + 2) + ((c - 265) % 4) * 2 ^ extra

example : (List.range 512).all (fun c => run unpackedBase [BitVec.ofNat 64 c] ==
    some (BitVec.ofNat 64 (rfcBase c))) = true := by decide +kernel
-- Bits above the ninth are not read.
example : run unpackedBase [BitVec.ofNat 64 (512 + 270)] = some 23 := by decide +kernel
-- Without the tables' bytes the loads are events, and the pair is not a plain entry.
example : HaleTrace.plain [1] (HaleTrace.readARMNear 4294969344 [4294969344] []
    (packed ++ unpack) 176) = none := by decide +kernel

/-! The same table on x86-64, in the function that takes the number of
extra bits out of the packed word. The compiler inlines the table
function, bounds the code with a constant taken off it, and loads at
the table's address less eight times that constant plus eight times
the code: `lea rcx,[rsi-0x109]; cmp rcx,7; jae` and then
`mov rax,[rax+rsi*8-0x848]`. That is the table from its start, under
the bound of the sum. -/

private def sysExtraCode : List Nat := [129, 230, 255, 1, 0, 0, 72, 141, 134, 226, 254, 255, 255, 72, 131, 248, 227, 115, 3, 49, 192, 195, 129, 254, 16, 1, 0, 0, 119, 42, 129, 254, 9, 1, 0, 0, 114, 237, 72, 141, 142, 247, 254, 255, 255, 184, 2, 0, 0, 0, 72, 131, 249, 7, 115, 15, 72, 141, 5, 89, 221, 254, 255, 72, 139, 132, 240, 184, 247, 255, 255, 195, 129, 254, 25, 1, 0, 0, 115, 34, 72, 141, 142, 239, 254, 255, 255, 184, 4, 0, 0, 0, 72, 131, 249, 7, 115, 229, 72, 141, 5, 103, 221, 254, 255, 72, 139, 132, 240, 120, 247, 255, 255, 195, 72, 129, 198, 231, 254, 255, 255, 49, 192, 72, 131, 254, 4, 15, 146, 192, 72, 141, 4, 128, 195]
private def sysExtraTables : List (Int × Nat × Nat) := [(98040,256,0x000000000000000080000000000000008000000000000000700000000000000070000000000000006000000000000000500000000000000050000000000000004000000000000000400000000000000030000000000000003000000000000000200000000000000010000000000000001000000000000000000000000000000000000000000000000000000000000000000000000000000040000000000000004000000000000000400000000000000030000000000000003000000000000000300000000000000030000000000000002000000000000000200000000000000020000000000000001000000000000000100000000000000010000000000000001), (98096,256,0x0000000000000000c000000000000000c000000000000000b000000000000000b000000000000000a000000000000000900000000000000090000000000000008000000000000000800000000000000070000000000000007000000000000000600000000000000050000000000000005000000000000000400000000000000040000000000000003000000000000000300000000000000020000000000000001000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000004000000000000000400000000000000040000000000000003000000000000000300000000000000030000000000000003)]
private def sysExtra : Option Expr :=
  HaleTrace.plain [6] (HaleTrace.readSysVNear 172384 [] sysExtraTables sysExtraCode 0)

/-- The number of extra bits for a length code, from the table of the RFC. -/
private def rfcExtra (c : Nat) : Nat :=
  if c < 265 || c > 284 then 0 else (c - 261) / 4

example : (List.range 512).all (fun c => run sysExtra [BitVec.ofNat 64 c] ==
    some (BitVec.ofNat 64 (rfcExtra c))) = true := by decide +kernel
-- Without the tables' bytes the loads are events, and it is not a plain entry.
example : HaleTrace.plain [6] (HaleTrace.readSysVNear 172384 [] [] sysExtraCode 0) = none := by
  decide +kernel
-- With the bound of the first table load raised from 7 to 8, the code
-- reads the word after the table for one length code and differs there.
private def sysExtraLoose : List Nat :=
  let i := (List.range sysExtraCode.length).find? fun i =>
    (sysExtraCode.drop i).take 5 == [0x48, 0x83, 0xf9, 0x07, 0x73]
  match i with
  | some i => sysExtraCode.take (i+3) ++ [0x08] ++ sysExtraCode.drop (i+4)
  | none => []
example : (List.range 512).all (fun c =>
    run (HaleTrace.plain [6] (HaleTrace.readSysVNear 172384 [] sysExtraTables sysExtraLoose 0))
      [BitVec.ofNat 64 c] == some (BitVec.ofNat 64 (rfcExtra c))) = false := by decide +kernel
