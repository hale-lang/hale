import Artifact
open HaleTrace
open HaleWord (Expr Regions run)

deriving instance DecidableEq for HaleWord.Cmp
deriving instance DecidableEq for HaleWord.Expr
deriving instance DecidableEq for HaleWord.Regions

private def patch (bs : List Nat) (at_ : Nat) (new : List Nat) : List Nat :=
  bs.take at_ ++ new ++ bs.drop (at_ + new.length)

/-- The word a tree returns when it is a single returning leaf. -/
private def returns : Tree → Option Term
  | .ret v => some v
  | _ => none

/-- Five times the first argument, as the readers build it: the
    argument and four of it. -/
private def fiveTimes : Expr :=
  .add (.input 0) (.add (.add (.input 0) (.input 0)) (.add (.input 0) (.input 0)))

/-! `fivefold` of folds.hl built for Linux x86-64, and edits of it. The
arena arrives in RDI and the argument in RSI. -/

private def sysCreate : Int := 181184
private def sysRelease : Int := 182336
private def sysFive : List Nat := [83,72,137,243,232,215,40,0,0,72,141,28,155,72,137,199,232,75,45,0,0,72,137,216,91,195,204,204,204,204,204,204]
private def sys (code : List Nat) : Option Expr :=
  bracket sysCreate sysRelease 7 [6] (readSysV 170720 [] code)

example : sys sysFive = some fiveTimes := by decide +kernel
-- The obligation, on this code.
example : Scratch sysCreate sysRelease 7 4 [6] (readSysV 170720 [] sysFive) (run (some fiveTimes)) := by
  have h := bracket_checked (create := sysCreate) (release := sysRelease) (arena := 7) (regs := [6])
    (t := readSysV 170720 [] sysFive) (by decide +kernel) 4
  rwa [show bracket sysCreate sysRelease 7 [6] (readSysV 170720 [] sysFive) = some fiveTimes
    by decide +kernel] at h
-- Under the subregion contract its region calls leave the regions as
-- they were, for any fresh child.
example (e : Env) (r : Regions) (parent : r.parent = e.reg 7)
    (fresh : (r.create (e.oracle 0)).isSome = true) :
    regions sysCreate sysRelease ((readSysV 170720 [] sysFive).run 4 e 0 fun _ => 8).1 r = some r :=
  (bracket_checked (create := sysCreate) (release := sysRelease) (arena := 7) (regs := [6])
    (t := readSysV 170720 [] sysFive) (by decide +kernel) 4).balanced (by decide) e r parent fresh

-- The release is gone: five NOPs in place of the call.
example : sys (patch sysFive 16 [0x90,0x90,0x90,0x90,0x90]) = none := by decide +kernel
-- The release is given what RDI happens to hold, not the subregion.
example : sys (patch sysFive 13 [0x90,0x90,0x90]) = none := by decide +kernel
-- The value returned is whatever the release returned.
example : sys (patch sysFive 21 [0x90,0x90,0x90]) = none := by decide +kernel
-- RBX is not restored: the pop goes to RCX.
example : sys (patch sysFive 24 [0x59]) = none := by decide +kernel
-- A word is stored through the argument before the first call.
example : sys (patch sysFive 1 [0x48,0x89,0x1e]) = none := by decide +kernel
-- The first call is to another routine, and the two are the other way round.
example : bracket sysRelease sysRelease 7 [6] (readSysV 170720 [] sysFive) = none := by decide +kernel
example : bracket sysRelease sysCreate 7 [6] (readSysV 170720 [] sysFive) = none := by decide +kernel
-- The subregion is opened on something other than the caller's arena.
example : bracket sysCreate sysRelease 6 [6] (readSysV 170720 [] sysFive) = none := by decide +kernel
-- The argument is not where the caller put it.
example : bracket sysCreate sysRelease 7 [2] (readSysV 170720 [] sysFive) = none := by decide +kernel
-- A different multiple is a different expression: the check accepts
-- the code and the value proof is what fails.
example : sys (patch sysFive 12 [0x5b]) =
    some (.add (.input 0) (.add (.input 0) (.input 0))) := by decide +kernel

/-! The same function built for macOS ARM64. The arena arrives in X0
and the argument in X1. -/

private def armCreate : Int := 4294979456
private def armRelease : Int := 4294980608
private def armFive : List Nat := [244,79,190,169,253,123,1,169,243,3,1,170,221,9,0,148,115,10,19,139,251,10,0,148,224,3,19,170,253,123,65,169,244,79,194,168,192,3,95,214]
private def arm (code : List Nat) : Option Expr :=
  bracket armCreate armRelease 0 [1] (readARM 4294969344 [] code)
private def nop : List Nat := [0x1f,0x20,0x03,0xd5]

example : arm armFive = some fiveTimes := by decide +kernel
example (e : Env) (r : Regions) (parent : r.parent = e.reg 0)
    (fresh : (r.create (e.oracle 0)).isSome = true) :
    regions armCreate armRelease ((readARM 4294969344 [] armFive).run 31 e 0 fun _ => 8).1 r = some r :=
  (bracket_checked (create := armCreate) (release := armRelease) (arena := 0) (regs := [1])
    (t := readARM 4294969344 [] armFive) (by decide +kernel) 31).balanced (by decide) e r parent fresh
-- The release is gone.
example : arm (patch armFive 20 nop) = none := by decide +kernel
-- X0 is left as the release returned it.
example : arm (patch armFive 24 nop) = none := by decide +kernel
-- The argument is saved after the first call, when X1 is no longer it.
example : arm (patch (patch armFive 8 nop) 16 [0x33,0x08,0x01,0x8b]) = none := by decide +kernel
-- A shift by four bits is the shift, added.
example : arm (patch armFive 16 [0x73,0x12,0x13,0x8b]) =
    some (.add (.input 0) (.shl (.input 0) 4)) := by decide +kernel
-- An arithmetic shift of the second operand is read; reserved shift=3 (ror) is refused.
example : arm (patch armFive 16 [0x73,0x12,0x93,0x8b]) =
    some (.add (.input 0) (.add (.shr (.bxor (.input 0) (.lit (BitVec.ofNat 64 (2^63)))) 4)
      (.lit (BitVec.ofInt 64 (-(2^59)))))) := by decide +kernel
example : arm (patch armFive 16 [0x73,0x12,0xd3,0x8b]) = none := by decide +kernel
-- A shift by one is three times the argument.
example : arm (patch armFive 16 [0x73,0x06,0x13,0x8b]) =
    some (.add (.input 0) (.add (.input 0) (.input 0))) := by decide +kernel

/-! A choice inside the subregion: `floor_sum`, the larger of two
arguments, twice. -/

private def armFloor : List Nat := [244,79,190,169,253,123,1,169,243,3,2,170,244,3,1,170,187,9,0,148,159,2,19,235,136,194,147,154,19,249,127,211,215,10,0,148,224,3,19,170,253,123,65,169,244,79,194,168,192,3,95,214]
private def sysFloor : List Nat := [65,86,83,80,72,137,211,73,137,246,232,81,40,0,0,73,57,222,73,15,79,222,72,1,219,72,137,199,232,191,44,0,0,72,137,216,72,131,196,8,91,65,94,195]
private def larger : Expr := .pick .le (.input 0) (.input 1) (.input 1) (.input 0)

example : bracket armCreate armRelease 0 [1,2] (readARM 4294969476 [] armFloor) =
    some (.add larger larger) := by decide +kernel
example : bracket sysCreate sysRelease 7 [6,2] (readSysV 170848 [] sysFloor) =
    some (.add larger larger) := by decide +kernel
-- One argument register short, the second is not an argument at all.
example : bracket sysCreate sysRelease 7 [6] (readSysV 170848 [] sysFloor) = none := by
  decide +kernel

/-! The address arithmetic and shifts the readers now follow. -/

-- lea rax,[rsi+rsi*2]; ret.
example : returns (readSysV 0 [] [0x48,0x8d,0x04,0x76,0xc3]) =
    some (.add (.arg 6) (.add (.arg 6) (.arg 6))) := by decide +kernel
-- lea rax,[rsi+rdx*8+16]; ret.
example : returns (readSysV 0 [] [0x48,0x8d,0x44,0xd6,0x10,0xc3]) =
    some (.plus (.add (.arg 6) (.add (.add (.add (.arg 2) (.arg 2)) (.add (.arg 2) (.arg 2)))
      (.add (.add (.arg 2) (.arg 2)) (.add (.arg 2) (.arg 2))))) 16) := by decide +kernel
-- lea rax,[r14+rbx*2]; ret, with the extended base.
example : returns (readSysV 0 [] [0x49,0x8d,0x04,0x5e,0xc3]) =
    some (.add (.arg 14) (.add (.arg 3) (.arg 3))) := by decide +kernel
-- lea rax,[rsi+rsi*2-256]; ret, with a 32-bit displacement.
example : returns (readSysV 0 [] [0x48,0x8d,0x84,0x76,0x00,0xff,0xff,0xff,0xc3]) =
    some (.plus (.add (.arg 6) (.shl (.arg 6) 1)) (-256)) := by decide +kernel
-- lea rax,[rsi*2+0]; ret, with no base.
example : returns (readSysV 0 [] [0x48,0x8d,0x04,0x75,0,0,0,0,0xc3]) =
    some (.add (.arg 6) (.arg 6)) := by decide +kernel
-- The stack pointer as destination or as the base beside an index is
-- not followed.
example : returns (readSysV 0 [] [0x48,0x8d,0x84,0x74,0,0,0,0,0xc3]) = none := by decide +kernel
example : returns (readSysV 0 [] [0x48,0x8d,0x24,0x76,0xc3]) = none := by decide +kernel
-- lsl x0,x1,#1, #3 and #4; ret. Sign-extending sbfiz is not followed. The
-- same instruction with a shift by none is a right shift by zero, and
-- lsr x0,x1,#5 a right shift by five.
example : returns (readARM 0 [] [0x20,0xf8,0x7f,0xd3,0xc0,0x03,0x5f,0xd6]) =
    some (.add (.arg 1) (.arg 1)) := by decide +kernel
example : returns (readARM 0 [] [0x20,0xf0,0x7d,0xd3,0xc0,0x03,0x5f,0xd6]) =
    some (.add (.add (.add (.arg 1) (.arg 1)) (.add (.arg 1) (.arg 1)))
      (.add (.add (.arg 1) (.arg 1)) (.add (.arg 1) (.arg 1)))) := by decide +kernel
example : returns (readARM 0 [] [0x20,0xec,0x7c,0xd3,0xc0,0x03,0x5f,0xd6]) =
    some (.shl (.band (.arg 1) (.lit (2^60 - 1))) 4) := by decide +kernel
example : returns (readARM 0 [] [0x20,0xec,0x7c,0x93,0xc0,0x03,0x5f,0xd6]) = none := by
  decide +kernel
example : returns (readARM 0 [] [0x20,0xfc,0x40,0xd3,0xc0,0x03,0x5f,0xd6]) =
    some (.shr (.arg 1) 0) := by decide +kernel
example : returns (readARM 0 [] [0x20,0xfc,0x45,0xd3,0xc0,0x03,0x5f,0xd6]) =
    some (.shr (.arg 1) 5) := by decide +kernel
-- A field taken from the middle of a word, ubfx x0,x1,#4,#8, is the
-- shift and a mask of its width. The same field sign-extended,
-- sbfx x0,x1,#4,#8, is not followed.
example : returns (readARM 0 [] [0x20,0x2c,0x44,0xd3,0xc0,0x03,0x5f,0xd6]) =
    some (.band (.shr (.arg 1) 4) (.lit 255)) := by decide +kernel
example : returns (readARM 0 [] [0x20,0x2c,0x44,0x93,0xc0,0x03,0x5f,0xd6]) = none := by
  decide +kernel
-- add x0,x1,x2,lsl #3 and lsr #3; ret. Reserved shift=3 is not followed.
example : returns (readARM 0 [] [0x20,0x0c,0x02,0x8b,0xc0,0x03,0x5f,0xd6]) =
    some (.add (.arg 1) (.add (.add (.add (.arg 2) (.arg 2)) (.add (.arg 2) (.arg 2)))
      (.add (.add (.arg 2) (.arg 2)) (.add (.arg 2) (.arg 2))))) := by decide +kernel
example : returns (readARM 0 [] [0x20,0x0c,0x42,0x8b,0xc0,0x03,0x5f,0xd6]) =
    some (.add (.arg 1) (.shr (.arg 2) 3)) := by decide +kernel
example : returns (readARM 0 [] [0x20,0x0c,0xc2,0x8b,0xc0,0x03,0x5f,0xd6]) = none := by
  decide +kernel

-- mul x0,x1,x2; ret, and imul rax,rsi; ret. madd x0,x1,x2,x3 adds a
-- fourth register to the product and msub subtracts the product from it;
-- smulh (the high word of a 128-bit product) is not followed.
example : returns (readARM 0 [] [0x20,0x7c,0x02,0x9b,0xc0,0x03,0x5f,0xd6]) =
    some (.mul (.arg 1) (.arg 2)) := by decide +kernel
example : returns (readARM 0 [] [0x20,0x0c,0x02,0x9b,0xc0,0x03,0x5f,0xd6]) =
    some (.add (.arg 3) (.mul (.arg 1) (.arg 2))) := by decide +kernel
example : returns (readARM 0 [] [0x20,0x8c,0x02,0x9b,0xc0,0x03,0x5f,0xd6]) =
    some (.sub (.arg 3) (.mul (.arg 1) (.arg 2))) := by decide +kernel
example : returns (readARM 0 [] [0x20,0x7c,0x42,0x9b,0xc0,0x03,0x5f,0xd6]) = none := by
  decide +kernel
example : returns (readSysV 0 [] [0x48,0x0f,0xaf,0xc6,0xc3]) =
    some (.mul (.arg 0) (.arg 6)) := by decide +kernel

-- bic x0,x1,x1,asr #63; ret: the argument where it is not negative,
-- zero where it is. With two different registers it is not followed.
example : returns (readARM 0 [] [0x20,0xfc,0xa1,0x8a,0xc0,0x03,0x5f,0xd6]) =
    some (.pick 8 .lt (.arg 1) (.lit 0) (.lit 0) (.arg 1)) := by decide +kernel
example : returns (readARM 0 [] [0x20,0xfc,0xa2,0x8a,0xc0,0x03,0x5f,0xd6]) = none := by
  decide +kernel
-- The same on x86-64, in two steps: mov rax,rsi; sar rax,63;
-- andn rax,rax,rsi; ret. The shift alone is the sign mask, and ANDN
-- is followed only with that mask of its own third operand.
example : returns (readSysV 0 [] [0x48,0x89,0xf0, 0x48,0xc1,0xf8,0x3f, 0xc4,0xe2,0xf8,0xf2,0xc6, 0xc3]) =
    some (.pick 8 .lt (.arg 6) (.lit 0) (.lit 0) (.arg 6)) := by decide +kernel
example : returns (readSysV 0 [] [0x48,0x89,0xf0, 0x48,0xc1,0xf8,0x3f, 0xc3]) =
    some (.pick 8 .lt (.arg 6) (.lit 0) (.lit (2^64-1)) (.lit 0)) := by decide +kernel
-- ANDN with the mask of another register is refused; sar by 62 is read and ror is refused.
example : returns (readSysV 0 [] [0x48,0x89,0xf0, 0x48,0xc1,0xf8,0x3f, 0xc4,0xe2,0xf8,0xf2,0xc2, 0xc3]) =
    none := by decide +kernel
example : returns (readSysV 0 [] [0x48,0x89,0xf0, 0x48,0xc1,0xf8,0x3e, 0xc3]) =
    some ((Term.arg 6).ashr 62) := by decide +kernel
example : returns (readSysV 0 [] [0x48,0x89,0xf0, 0x48,0xc1,0xc8,0x3e, 0xc3]) = none := by
  decide +kernel
-- That term is the word with its negative values cleared.
example (x : W) : (Term.pick 8 .lt (.arg 1) (.lit 0) (.lit 0) (.arg 1)).eval 31 (fun _ => 8)
    ⟨fun _ => x, fun _ => 0, fun _ => 0⟩ = HaleWord.clearNegative x := by
  simp only [Term.eval, Rel.test, HaleWord.clearNegative, BitVec.slt]
  by_cases neg : x.toInt < 0
  · have ones : x.sshiftRight 63 = BitVec.allOnes 64 := by
      apply BitVec.eq_of_toInt_eq
      rw [BitVec.toInt_sshiftRight, Int.shiftRight_eq_div_pow]
      have lo := BitVec.le_toInt x
      simp at lo ⊢
      omega
    simp [neg, ones]
  · have zero : x.sshiftRight 63 = 0 := by
      apply BitVec.eq_of_toInt_eq
      rw [BitVec.toInt_sshiftRight, Int.shiftRight_eq_div_pow]
      have hi := BitVec.toInt_lt (x := x)
      simp at hi ⊢
      omega
    simp [neg, zero]
    rw [show (18446744073709551615#64 : BitVec 64) = BitVec.allOnes 64 by decide,
      BitVec.and_allOnes]

/-! What has an expression over the arguments. -/

example : (Term.add (.arg 6) (.lit 2)).expr [6] = some (.add (.input 0) (.lit 2)) := by decide
example : (Term.mul (.arg 2) (.arg 6)).expr [6, 2] = some (.mul (.input 1) (.input 0)) := by decide
-- A call's result, a loaded word, a register the reader lost, an
-- address and a register that is no argument have none.
example : (Term.result 0).expr [6] = none := by decide
example : (Term.read 0).expr [6] = none := by decide
example : (Term.fresh 3).expr [6] = none := by decide
example : (Term.frame 8).expr [6] = none := by decide
example : (Term.arg 7).expr [6] = none := by decide
-- A choice made on less than a whole word has none.
example : (Term.pick 4 .eq (.arg 6) (.lit 0) (.arg 6) (.lit 1)).expr [6] = none := by decide

/-! The region calls of a run, on the contract. -/

private def start : Regions := ⟨1, []⟩
-- Opened and released.
example : regions 10 20 [.call 10 [1] [] 5, .call 20 [5] [] 0] start = some start := by decide
-- Left open: the child is still there.
example : regions 10 20 [.call 10 [1] [] 5] start = some ⟨1, [5]⟩ := by decide
-- Released twice, released without being opened, and opened on an
-- arena that is not the parent.
example : regions 10 20 [.call 10 [1] [] 5, .call 20 [5] [] 0, .call 20 [5] [] 0] start = none := by
  decide
example : regions 10 20 [.call 20 [5] [] 0] start = none := by decide
example : regions 10 20 [.call 10 [2] [] 5] start = none := by decide
-- Two children are released newest first.
example : regions 10 20 [.call 10 [1] [] 5, .call 10 [1] [] 6, .call 20 [5] [] 0] start = none := by
  decide
-- A null child and a child that is the parent are not fresh.
example : regions 10 20 [.call 10 [1] [] 0] start = none := by decide
example : regions 10 20 [.call 10 [1] [] 1] start = none := by decide

/-! A linked entry against a reference body. -/

open HaleIR in
example : HaleReference.Computes (run (some (.add (.input 0) (.input 0))))
    (.add (.arg ⟨0, by decide⟩) (.arg ⟨0, by decide⟩) : HaleIR.Expr 1 .word) := by
  intro ρ
  rfl
-- A body the entry does not compute.
open HaleIR in
example : ¬ HaleReference.Computes (run (some (.input 0))) (.lit 1 : HaleIR.Expr 1 .word) := by
  intro h
  have at0 := h (fun _ => 0)
  simp [run, Expr.eval, HaleIR.eval, List.ofFn, Fin.foldr, Fin.foldr.loop, List.getD] at at0

-- Where each function is named once, the entry for a function is the
-- one entry. Two bodies under one function are not such a list, and
-- the decision that guards `member` refuses it.
open HaleIR in
example (a b : Body 1) (entries : List (Body 1)) (once : (entries.map Body.fn).Nodup)
    (ha : a ∈ entries) (hb : b ∈ entries) (same : a.fn = b.fn) : a = b :=
  HaleReference.same_entry entries once a ha b hb same
open HaleIR in
example : ¬ ([(⟨1, .lit 0⟩ : Body 1), ⟨1, .lit 1⟩].map Body.fn).Nodup := by decide
open HaleIR in
example : ([(⟨1, .lit 0⟩ : Body 1), ⟨2, .lit 1⟩].map Body.fn).Nodup := by decide
