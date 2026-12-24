import Artifact

open HaleWord
set_option maxHeartbeats 6000000

/-! Entries whose value is a choice over a few input bits. The
functions are those of `tariff.hl` as the compiler builds them for
x86-64 and for ARM64, each read by its trace reader into a tree with
the two region calls in it, and compared with its source body on every
value of the input bits the two read. Both readers are checked on
every host. -/

private def word (w : Nat) : List Nat :=
  [w % 256, (w >>> 8) % 256, (w >>> 16) % 256, (w >>> 24) % 256]

/-- `charge(a, b)`: `d = (a - b) & 63`, then `d + d` where `d < 23`
    and 46 elsewhere. -/
private def chargeBody : HaleIR.Expr 2 .word :=
  let d : HaleIR.Expr 2 .word := .band (.sub (.arg ⟨0, by decide⟩) (.arg ⟨1, by decide⟩)) (.lit 63)
  .choose (.lt d (.lit 23)) (.add d d) (.lit 46)

/-- `invert(a)`: `v = a & 31`, then `v + 24` where `v < 8` and `v - 8`
    elsewhere. -/
private def invertBody : HaleIR.Expr 1 .word :=
  let v : HaleIR.Expr 1 .word := .band (.arg ⟨0, by decide⟩) (.lit 31)
  .choose (.lt v (.lit 8)) (.add v (.lit 24)) (.sub v (.lit 8))

-- x86-64 `charge`: push r14; push rbx; push rax; mov rbx,rdx;
-- mov r14,rsi; call create; sub r14d,ebx; and r14d,0x3f;
-- lea ecx,[r14+r14]; cmp r14d,0x17; mov ebx,0x2e; cmovb rbx,rcx;
-- mov rdi,rax; call release; mov rax,rbx; add rsp,8; pop rbx; pop r14; ret.
private def sysCharge : Option Expr :=
  HaleTrace.bracket 181184 182336 7 [6, 2] (HaleTrace.readSysV 170816 []
    [0x41,0x56, 0x53, 0x50, 0x48,0x89,0xd3, 0x49,0x89,0xf6, 0xe8,0x71,0x28,0x00,0x00,
     0x41,0x29,0xde, 0x41,0x83,0xe6,0x3f, 0x43,0x8d,0x0c,0x36, 0x41,0x83,0xfe,0x17,
     0xbb,0x2e,0x00,0x00,0x00, 0x48,0x0f,0x42,0xd9, 0x48,0x89,0xc7, 0xe8,0xd1,0x2c,0x00,0x00,
     0x48,0x89,0xd8, 0x48,0x83,0xc4,0x08, 0x5b, 0x41,0x5e, 0xc3])

-- ARM64 `charge`: stp x20,x19,[sp,#-32]!; stp x29,x30,[sp,#16];
-- mov x19,x2; mov x20,x1; bl create; sub w8,w20,w19; and x8,x8,#0x3f;
-- lsl x9,x8,#1; mov w10,#0x2e; cmp x8,#0x17; csel x19,x9,x10,lo;
-- bl release; mov x0,x19; ldp x29,x30,[sp,#16]; ldp x20,x19,[sp],#32; ret.
private def armChargeWith (compare : Nat) : Option Expr :=
  HaleTrace.bracket 4294978624 4294979712 0 [1, 2] (HaleTrace.readARM 4294969344 []
    (word 0xa9be4ff4 ++ word 0xa9017bfd ++ word 0xaa0203f3 ++ word 0xaa0103f4 ++
     word 0x9400090c ++ word 0x4b130288 ++ word 0x92401508 ++ word 0xd37ff909 ++
     word 0x528005ca ++ word compare ++ word 0x9a8a3133 ++ word 0x94000a15 ++
     word 0xaa1303e0 ++ word 0xa9417bfd ++ word 0xa8c24ff4 ++ word 0xd65f03c0))
private def armCharge : Option Expr := armChargeWith 0xf1005d1f

example : finiteAgree sysCharge chargeBody = true := by decide +kernel
example : finiteAgree armCharge chargeBody = true := by decide +kernel

-- What agreement gives: on every input the entry returns the word the
-- model's evaluator gives for the body.
example (ρ : HaleIR.Inputs 2) :
    run armCharge (List.ofFn ρ) = some (HaleIR.eval ρ chargeBody) :=
  finite_agree (by decide +kernel) ρ

-- The two read six bits of each input, so the comparison is carried
-- out, on 4096 values.
example : (armCharge.bind (Expr.model 2)).map
    (fun ir => (List.finRange 2).map (HaleIR.Finite.width ir chargeBody)) = some [6, 6] := by
  decide +kernel
example : unsettled sysCharge chargeBody = false := by decide +kernel

-- `cmp x8,#0x16` in place of `cmp x8,#0x17`: the entry differs from
-- the body where the masked difference is 22, and is refused.
example : finiteAgree (armChargeWith 0xf100591f) chargeBody = false := by decide +kernel

-- x86-64 `invert`: push rbx; mov rbx,rsi; call create; and ebx,0x1f;
-- mov rcx,rbx; or rcx,0x18; sub rbx,8; cmovb rbx,rcx; mov rdi,rax;
-- call release; mov rax,rbx; pop rbx; ret. The condition is the carry
-- of the subtraction itself.
private def sysInvert : Option Expr :=
  HaleTrace.bracket 181184 182336 7 [6] (HaleTrace.readSysV 170880 []
    [0x53, 0x48,0x89,0xf3, 0xe8,0x37,0x28,0x00,0x00, 0x83,0xe3,0x1f, 0x48,0x89,0xd9,
     0x48,0x83,0xc9,0x18, 0x48,0x83,0xeb,0x08, 0x48,0x0f,0x42,0xd9, 0x48,0x89,0xc7,
     0xe8,0x9d,0x2c,0x00,0x00, 0x48,0x89,0xd8, 0x5b, 0xc3])

-- ARM64 `invert`: stp; stp; mov x19,x1; bl create; and x8,x19,#0x1f;
-- orr x9,x8,#0x18; sub x8,x8,#8; tst x19,#0x18; csel x19,x9,x8,eq;
-- bl release; mov x0,x19; ldp; ldp; ret. The condition is a test of
-- two bits, which the source does not have.
private def armInvert : Option Expr :=
  HaleTrace.bracket 4294978624 4294979712 0 [1] (HaleTrace.readARM 4294969408 []
    (word 0xa9be4ff4 ++ word 0xa9017bfd ++ word 0xaa0103f3 ++ word 0x940008fd ++
     word 0x92401268 ++ word 0xb27d0509 ++ word 0xd1002108 ++ word 0xf27d067f ++
     word 0x9a880133 ++ word 0x94000a07 ++ word 0xaa1303e0 ++ word 0xa9417bfd ++
     word 0xa8c24ff4 ++ word 0xd65f03c0))

example : finiteAgree sysInvert invertBody = true := by decide +kernel
example : finiteAgree armInvert invertBody = true := by decide +kernel
-- The other function's body is not accepted.
example : finiteAgree armInvert
    (.band (.arg ⟨0, by decide⟩) (.lit 31) : HaleIR.Expr 1 .word) = false := by decide +kernel

/-- `marker(x)` of `scalar_choice.hl`: one where bit 1 of `x` is clear
    and zero where it is set, shifted left by one. -/
private def markerBody : HaleIR.Expr 1 .word :=
  .shl (.choose (.eq (.band (.arg ⟨0, by decide⟩) (.lit 2)) (.lit 0)) (.lit 1) (.lit 0))
    ⟨1, by decide⟩

-- Neither compiler keeps the choice. x86-64: mov rax,rsi; not eax;
-- and eax,2; ret. ARM64: mvn w8,w1; and x0,x8,#2; ret. One input bit
-- is read, and the two are compared on its two values.
example : finiteAgree ((haleSysV 1 [0x48,0x89,0xf0, 0xf7,0xd0, 0x83,0xe0,0x02, 0xc3]).map
    Entry.value) markerBody = true := by decide +kernel
example : finiteAgree ((haleARM 1 (word 0x2a2103e8 ++ word 0x927f0100 ++ word 0xd65f03c0)).map
    Entry.value) markerBody = true := by decide +kernel
-- `and eax,4` in place of `and eax,2` is refused.
example : finiteAgree ((haleSysV 1 [0x48,0x89,0xf0, 0xf7,0xd0, 0x83,0xe0,0x04, 0xc3]).map
    Entry.value) markerBody = false := by decide +kernel

-- An expression that reads two whole words is not compared at all, and
-- an entry that was refused has nothing to compare.
example : unsettled (some (.add (.input 0) (.input 1))) chargeBody = true := by decide +kernel
example : unsettled none chargeBody = true := by decide +kernel
example : finiteAgree none chargeBody = false := by decide +kernel

/-! The unsigned order is read from the carry of a subtraction, and
from nothing else. -/

private def stuckAt (pc : Nat) : HaleTrace.Tree → Bool
  | .stuck at_ => at_ == pc
  | _ => false
private def returns : HaleTrace.Tree → Bool
  | .ret _ => true
  | _ => false

-- cmp x1,#0x18; csel x0,x1,x2,lo; ret is read.
example : returns (HaleTrace.readARM 0 []
    (word 0xf100603f ++ word 0x9a823020 ++ word 0xd65f03c0)) = true := by decide +kernel
-- tst x1,#0x18 leaves no carry of a subtraction: the same csel is not read.
example : stuckAt 4 (HaleTrace.readARM 0 []
    (word 0xf27d043f ++ word 0x9a823020 ++ word 0xd65f03c0)) = true := by decide +kernel
-- Its equality is read, as before.
example : returns (HaleTrace.readARM 0 []
    (word 0xf27d043f ++ word 0x9a820020 ++ word 0xd65f03c0)) = true := by decide +kernel
-- A subtraction of zero is not recorded as one: cmp x1,#0; csel lo.
example : stuckAt 4 (HaleTrace.readARM 0 []
    (word 0xf100003f ++ word 0x9a823020 ++ word 0xd65f03c0)) = true := by decide +kernel
-- x86-64: cmp rsi,0x18; cmovb rax,rsi; ret is read, and after
-- test rsi,rsi the same cmovb is not.
example : returns (HaleTrace.readSysV 0 []
    [0x48,0x83,0xfe,0x18, 0x48,0x0f,0x42,0xc6, 0xc3]) = true := by decide +kernel
example : stuckAt 3 (HaleTrace.readSysV 0 []
    [0x48,0x85,0xf6, 0x48,0x0f,0x42,0xc6, 0xc3]) = true := by decide +kernel

-- A conditional jump on the unsigned order makes a branch of the tree,
-- from the same record: cmp rsi,0x18; jb; ret; ret, and on ARM64
-- cmp x1,#0x18; b.lo; ret; ret.
private def forks : HaleTrace.Tree → Bool
  | .branch _ (.ret _) (.ret _) => true
  | _ => false
example : forks (HaleTrace.readSysV 0 [] [0x48,0x83,0xfe,0x18, 0x72,0x01, 0xc3, 0xc3]) = true := by
  decide +kernel
example : forks (HaleTrace.readARM 0 []
    (word 0xf100603f ++ word 0x54000043 ++ word 0xd65f03c0 ++ word 0xd65f03c0)) = true := by
  decide +kernel
-- After a test of a result against zero the same jumps are not read.
example : stuckAt 3 (HaleTrace.readSysV 0 [] [0x48,0x85,0xf6, 0x72,0x01, 0xc3, 0xc3]) = true := by
  decide +kernel
example : stuckAt 4 (HaleTrace.readARM 0 []
    (word 0xf27d043f ++ word 0x54000043 ++ word 0xd65f03c0 ++ word 0xd65f03c0)) = true := by
  decide +kernel

/-- `lookup(x)` of `fixed_codes.hl`: the fixed Huffman alphabet on a
    nine-bit prefix, five ranges of it. -/
private def lookupBody : HaleIR.Expr 1 .word :=
  let p : HaleIR.Expr 1 .word := .band (.arg ⟨0, by decide⟩) (.lit 511)
  .choose (.le (.lit 400) p) (.sub p (.lit 256))
    (.choose (.le (.lit 396) p) (.lit (-1))
      (.choose (.le (.lit 384) p) (.add (.shr p ⟨1, by decide⟩) (.lit 88))
        (.choose (.le (.lit 96) p) (.shr (.sub p (.lit 96)) ⟨1, by decide⟩)
          (.bor (.shr p ⟨2, by decide⟩) (.lit 256)))))

-- ARM64 `lookup` is straight-line: and x8,x19,#0x1ff; sub x9,x8,#0x100;
-- mov x10,#-1; lsr x11,x8,#2; orr x11,x11,#0x100; subs x12,x8,#0x60;
-- lsr x12,x12,#1; csel x11,x11,x12,lo; lsr x12,x8,#1; add x12,x12,#0x58;
-- cmp x8,#0x180; csel x11,x11,x12,lo; cmp x8,#0x18b; csel x10,x10,x11,hi;
-- cmp x8,#0x18f; csel x19,x9,x10,hi, between the two region calls. It
-- reads nine input bits, and is compared on their 512 values.
private def armLookup : Option Expr :=
  HaleTrace.bracket 4294979392 4294980480 0 [1] (HaleTrace.readARM 4294969548 []
    (word 0xa9be4ff4 ++ word 0xa9017bfd ++ word 0xaa0103f3 ++ word 0x9400099a ++
     word 0x92402268 ++ word 0xd1040109 ++ word 0x9280000a ++ word 0xd342fd0b ++
     word 0xb278016b ++ word 0xf101810c ++ word 0xd341fd8c ++ word 0x9a8c316b ++
     word 0xd341fd0c ++ word 0x9101618c ++ word 0xf106011f ++ word 0x9a8c316b ++
     word 0xf1062d1f ++ word 0x9a8b814a ++ word 0xf1063d1f ++ word 0x9a8a8133 ++
     word 0x94000a99 ++ word 0xaa1303e0 ++ word 0xa9417bfd ++ word 0xa8c24ff4 ++
     word 0xd65f03c0))
example : finiteAgree armLookup lookupBody = true := by decide +kernel

/-! A scratch entry may branch between the creation and the release.
Every path has to end in the release of what the creation returned and
a return, and the word returned is the choice on the tests. -/

private def released (v : HaleTrace.Term) : HaleTrace.Tree :=
  .step (.call 200 [.result 0] []) (.ret v)
private def branching (other : HaleTrace.Tree) : HaleTrace.Tree :=
  .step (.call 100 [.arg 7] []) (.branch ⟨8, .arg 6, .lit 5, .lt⟩ (released (.arg 6)) other)

-- The argument where it is below five, and five elsewhere.
example : [3, 9].map (fun x => run (HaleTrace.bracket 100 200 7 [6]
    (branching (released (.lit 5)))) [x]) = [some 3, some 5] := by decide +kernel
-- What the check gives for such a tree is the obligation on its runs.
example : HaleTrace.Scratch 100 200 7 4 [6] (branching (released (.lit 5)))
    (run (HaleTrace.bracket 100 200 7 [6] (branching (released (.lit 5))))) :=
  HaleTrace.bracket_checked (by decide +kernel) 4
-- A path that returns without the release and one that releases
-- another word are refused.
example : HaleTrace.bracket 100 200 7 [6] (branching (.ret (.lit 5))) = none := by
  decide +kernel
example : HaleTrace.bracket 100 200 7 [6]
    (branching (.step (.call 200 [.arg 6] []) (.ret (.lit 5)))) = none := by decide +kernel
-- An equality of four bytes is the equality of the two low halves: the
-- argument where its low half is five, and five elsewhere.
private def halves (rel : HaleTrace.Rel) : HaleTrace.Tree :=
  .step (.call 100 [.arg 7] [])
    (.branch ⟨4, .arg 6, .lit 5, rel⟩ (released (.arg 6)) (released (.lit 5)))
example : [5, 4294967301, 9].map (fun x => run (HaleTrace.bracket 100 200 7 [6] (halves .eq)) [x]) =
    [some 5, some 4294967301, some 5] := by decide +kernel
-- An order on less than a whole word is refused.
example : HaleTrace.bracket 100 200 7 [6] (halves .lt) = none := by decide +kernel

-- The trace reader and the word reader decode the immediate of an
-- ARM64 logical instruction alike, on every value of its three fields.
example : ((List.range 2).all fun n => (List.range 64).all fun r => (List.range 64).all fun s =>
    HaleTrace.Arm.bitmask n r s == HaleWord.bitmask n r s) = true := by decide +kernel

/-! By cases of one input. A selector picks a base and a mask, and the
mask says how many bits of a second input are taken: the shape of a
table entry that carries its own extra-bits mask. The two inputs are
read on fifteen bits between them, which is more than is enumerated.
With the selector given, what is left of the two is the same text up
to the order of a sum. -/

private def selector : HaleIR.Expr 2 .word := .band (.arg ⟨0, by decide⟩) (.lit 3)

/-- The body: a choice of the mask, then the base added. -/
private def takeBody (last : W) : HaleIR.Expr 2 .word :=
  let mask : HaleIR.Expr 2 .word :=
    .choose (.eq selector (.lit 0)) (.lit 0)
      (.choose (.eq selector (.lit 1)) (.lit 1)
        (.choose (.eq selector (.lit 2)) (.lit 255) (.lit last)))
  .add (.mul selector (.lit 10)) (.band (.arg ⟨1, by decide⟩) mask)

/-- The code: the mask as a word looked up by the selector and shifted
    down, as a compiler builds it, and the sum the other way round.
    `again` masks the second input a second time, which changes no
    value and makes the text another. -/
private def takeCode (table : W) (again : Bool) : Expr :=
  let s : Expr := .band (.input 0) (.lit 3)
  let packed : Expr :=
    .pick .eq s (.lit 0) (.lit 0)
      (.pick .eq s (.lit 1) (.lit (1 <<< 20))
        (.pick .eq s (.lit 2) (.lit (255 <<< 20)) (.lit table)))
  let taken : Expr := .band (.input 1) (.shr packed 20)
  .add (if again then .band taken (.shr packed 20) else taken) (.add (.shl s 3) (.add s s))

example : unsettled (some (takeCode (8191 <<< 20) false)) (takeBody 8191) = true := by
  decide +kernel
example : stagedAgree (some (takeCode (8191 <<< 20) false)) (takeBody 8191) = true := by
  decide +kernel
-- What it gives: on every input the code returns the body's word.
example (ρ : HaleIR.Inputs 2) :
    run (some (takeCode (8191 <<< 20) false)) (List.ofFn ρ) =
      some (HaleIR.eval ρ (takeBody 8191)) :=
  staged_agree (by decide +kernel) ρ
-- A table whose last mask has one bit less differs from the body on
-- one value of the selector, and is refused.
example : stagedAgree (some (takeCode (4095 <<< 20) false)) (takeBody 8191) = false := by
  decide +kernel
-- With the selector given, what is left reads only the bits its mask
-- lets through: none for selector 0, thirteen for selector 3.
example : [0, 1, 2, 3].map (fun v =>
    ((takeCode (8191 <<< 20) false).model 2).map fun ir =>
      HaleIR.Finite.width (HaleIR.Finite.given ⟨0, by decide⟩ v ir)
        (HaleIR.Finite.given ⟨0, by decide⟩ v (takeBody 8191)) ⟨1, by decide⟩) =
    [some 0, some 1, some 8, some 13] := by decide +kernel

-- Masked twice, what is left is another text than the body's, though
-- no value differs, and is refused: the comparison is of texts, and
-- only the selector's values are enumerated.
example : stagedAgree (some (takeCode (1023 <<< 20) true)) (takeBody 1023) = false := by
  decide +kernel
-- An entry that was refused has nothing to compare.
example : stagedAgree none (takeBody 8191) = false := by decide +kernel
