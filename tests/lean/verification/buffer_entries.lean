import Artifact
open HaleTrace HaleTrace.Arrays HaleIR HaleIR.Buffer.Source

/-! Small routines beside trees that do and do not carry them out. Two
    arrays `a` and `b` of two words arrive in registers 1 and 2. Nothing
    is known of how they lie, so an order that matters where they
    overlap is an order that has to be kept. -/

private def shape : HaleIR.Buffer.Shape := ⟨[some 2, some 2], [], []⟩
private def lit {n : Nat} (x : Nat) : HaleIR.Expr n .word := .lit (BitVec.ofNat 64 x)
private def ok (code : Code 0) (t : Tree) : Bool :=
  settles (s := shape) [77] [1,2] ⟨[], code⟩ t

private def a (d : Int) : HaleTrace.Term := .plus (.arg 1) d
private def b (d : Int) : HaleTrace.Term := .plus (.arg 2) d
private def load (x : HaleTrace.Term) (n : Nat) (t : Tree) : Tree := .step (.load x n) t
private def store (x : HaleTrace.Term) (n : Nat) (v : HaleTrace.Term) (t : Tree) : Tree :=
  .step (.store x n v) t

-- let x = a[0]; b[1] = 7; return x
private def readFirst : Code 0 :=
  .load 0 (lit 0) (.store 1 (lit 1) (lit 7) (.pure (.result (.arg 0))))
example : ok readFirst (load (a 0) 8 (store (b 8) 8 (.lit 7) (.ret (.read 0)))) = true := by
  decide +kernel
-- The store moved above the load, which differs where a[0] is b[1].
example : ok readFirst (store (b 8) 8 (.lit 7) (load (a 0) 8 (.ret (.read 1)))) = false := by
  decide +kernel
-- Another word, another array, another value, no store, one store more.
example : [
    ok readFirst (load (a 0) 8 (store (b 0) 8 (.lit 7) (.ret (.read 0)))),
    ok readFirst (load (a 0) 8 (store (a 8) 8 (.lit 7) (.ret (.read 0)))),
    ok readFirst (load (a 0) 8 (store (b 8) 8 (.lit 8) (.ret (.read 0)))),
    ok readFirst (load (a 0) 8 (.ret (.read 0))),
    ok readFirst (load (a 0) 8 (store (b 8) 8 (.lit 7) (store (b 0) 8 (.lit 7) (.ret (.read 0)))))
  ] = [false,false,false,false,false] := by decide +kernel
-- A store of four bytes, a load that straddles two words, and a load of
-- one byte where the routine returns all eight.
example : [
    ok readFirst (load (a 0) 8 (store (b 8) 4 (.lit 7) (.ret (.read 0)))),
    ok readFirst (load (a 4) 8 (store (b 8) 8 (.lit 7) (.ret (.read 0)))),
    ok readFirst (load (a 0) 1 (store (b 8) 8 (.lit 7) (.ret (.read 0))))
  ] = [false,false,false] := by decide +kernel
-- A load past the array, though its value is not used.
example : ok readFirst
    (load (a 0) 8 (load (a 16) 8 (store (b 8) 8 (.lit 7) (.ret (.read 0))))) = false := by
  decide +kernel
-- A runtime call between them keeps both, and any other call does not.
example : [77, 78].map (fun (f : Int) =>
    ok readFirst (load (a 0) 8 (.step (.call f [] []) (store (b 8) 8 (.lit 7) (.ret (.read 0)))))) =
    [true,false] := by decide +kernel
-- What a runtime call returns is any word, so it cannot be the result.
example : ok readFirst (load (a 0) 8 (.step (.call 77 [] []) (store (b 8) 8 (.lit 7)
    (.ret (.result 1))))) = false := by decide +kernel
-- Code that halts or was not read.
example : [Tree.halt, Tree.stuck 4].map (fun t =>
    ok readFirst (load (a 0) 8 (store (b 8) 8 (.lit 7) t))) = [false,false] := by decide +kernel

-- let x = a[0]; m[1] = 7; a[0] = x; return x. Where m is a the last
-- store changes nothing, and code may leave it out or not. Where m is b
-- it may undo the one before, and has to be there.
private def putBack (m : Fin 2) : Code 0 :=
  .load 0 (lit 0) (.store m (lit 1) (lit 7) (.store 0 (lit 0) (.arg 0) (.pure (.result (.arg 0)))))
private def kept (at_ : HaleTrace.Term) (last : Bool) : Tree :=
  load (a 0) 8 (store at_ 8 (.lit 7)
    (if last then store (a 0) 8 (.read 0) (.ret (.read 0)) else .ret (.read 0)))
example : [ok (putBack 0) (kept (a 8) true), ok (putBack 0) (kept (a 8) false),
    ok (putBack 1) (kept (b 8) true), ok (putBack 1) (kept (b 8) false)] =
    [true,true,true,false] := by decide +kernel

-- a[0] = 1; a[1] = 2; return a[0]. Words of one array a word apart can
-- be stored in either order, and the last store to a word is the one
-- that stays.
private def twoWords : Code 0 :=
  .store 0 (lit 0) (lit 1) (.store 0 (lit 1) (lit 2) (.load 0 (lit 0) (.pure (.result (.arg 0)))))
example : [
    ok twoWords (store (a 0) 8 (.lit 1) (store (a 8) 8 (.lit 2) (.ret (.lit 1)))),
    ok twoWords (store (a 8) 8 (.lit 2) (store (a 0) 8 (.lit 1) (.ret (.lit 1)))),
    ok twoWords (store (a 0) 8 (.lit 9) (store (a 8) 8 (.lit 2)
      (store (a 0) 8 (.lit 1) (.ret (.lit 1))))),
    ok twoWords (store (a 0) 8 (.lit 1) (store (a 8) 8 (.lit 2)
      (store (a 0) 8 (.lit 9) (.ret (.lit 1)))))
  ] = [true,true,true,false] := by decide +kernel

-- a[0] = 1; b[0] = 2. The arrays can be one array, so the order stays.
private def twoArrays : Code 0 :=
  .store 0 (lit 0) (lit 1) (.store 1 (lit 0) (lit 2) (.pure (.result (lit 0))))
example : [
    ok twoArrays (store (a 0) 8 (.lit 1) (store (b 0) 8 (.lit 2) (.ret (.lit 0)))),
    ok twoArrays (store (b 0) 8 (.lit 2) (store (a 0) 8 (.lit 1) (.ret (.lit 0))))
  ] = [true,false] := by decide +kernel

-- A subscript outside the array leaves no routine to carry out.
example : ok (.store 0 (lit 2) (lit 1) (.pure (.result (lit 0))))
    (store (a 16) 8 (.lit 1) (.ret (.lit 0))) = false := by decide +kernel
example : ok (.store 0 (.lit (-1)) (lit 1) (.pure (.result (lit 0))))
    (store (a (-8)) 8 (.lit 1) (.ret (.lit 0))) = false := by decide +kernel

/-! Guards. `i` is the word argument in register 6, and a path knows how
    its tests went. A routine whose access no test confines has no result
    for every input, so nothing carries it out. -/

private def fourth (code : Code 1) (t : Tree) : Bool :=
  settles (s := ⟨[some 4, none], [], []⟩) [77] [1,6] ⟨[1], code⟩ t
private def i : HaleIR.Expr 1 .word := .arg ⟨0, by decide⟩
private def cell (x : Term) : Term := .add (.arg 1) (.shl x 3)
private def refusal : Code 1 := .pure (.result (lit 9))
private def below (n : Nat) (rel : Rel := .lt) (yes no : Tree) : Tree :=
  .branch ⟨8, .arg 6, .lit n, rel⟩ yes no

-- if i < 0 { return 9; } if i >= 4 { return 9; } a[i] = 1; return 0;
private def guarded (n : Nat) (write : Code 1) : Code 1 :=
  .branch (.lt i (lit 0)) refusal (.branch (.lt i (lit n)) write refusal)
private def write (x : HaleIR.Expr 1 .word) : Code 1 := .store 0 x (lit 1) (.pure (.result (lit 0)))
private def wrote (x : Term) : Tree := store (cell x) 8 (.lit 1) (.ret (.lit 0))
private def nine : Tree := .ret (.lit 9)
-- The compiler's one unsigned test for the two of the source.
private def once (n : Nat) (yes : Tree) : Tree :=
  .branch ⟨8, (Term.arg 6).flipped, (Term.lit n).flipped, .lt⟩ yes nine

example : [
    fourth (guarded 4 (write i)) (below 0 .lt nine (below 4 .lt (wrote (.arg 6)) nine)),
    fourth (guarded 4 (write i)) (once 4 (wrote (.arg 6))),
    -- An entry that guards one word less or one word more.
    fourth (guarded 4 (write i)) (once 3 (wrote (.arg 6))),
    fourth (guarded 4 (write i)) (once 5 (wrote (.arg 6))),
    -- The arms exchanged, no test for a negative index, and no guard.
    fourth (guarded 4 (write i)) (.branch ⟨8, (Term.arg 6).flipped, (Term.lit 4).flipped, .lt⟩ nine
      (wrote (.arg 6))),
    fourth (guarded 4 (write i)) (below 4 .lt (wrote (.arg 6)) nine),
    fourth (guarded 4 (write i)) (wrote (.arg 6)),
    -- A write before the refusal.
    fourth (guarded 4 (write i)) (store (cell (.lit 0)) 8 (.lit 1) (once 4 (wrote (.arg 6))))
  ] = [true,true,false,false,false,false,false,false] := by decide +kernel
-- A source that admits a fifth index, and one that tests nothing.
example : [
    fourth (guarded 5 (write i)) (once 5 (wrote (.arg 6))),
    fourth (write i) (wrote (.arg 6))
  ] = [false,false] := by decide +kernel
-- The last word but i, as `3 - i` and as the compiler's `3 ^ i`, which
-- is the same word under the guard alone. `2 ^ i` is another word.
example : [
    fourth (guarded 4 (write (.sub (lit 3) i))) (once 4 (wrote (.sub (.lit 3) (.arg 6)))),
    fourth (guarded 4 (write (.sub (lit 3) i))) (once 4 (wrote (.bxor (.arg 6) (.lit 3)))),
    fourth (guarded 4 (write (.sub (lit 3) i))) (once 4 (wrote (.bxor (.arg 6) (.lit 2)))),
    fourth (guarded 4 (write (.sub (lit 3) i))) (once 4 (wrote (.arg 6)))
  ] = [true,true,false,false] := by decide +kernel

/-! The instructions these entries use, on words. The registers hold `x`
    and `y`, and a load answers `z`. -/

private def answer (x y z : W) (i j : Nat) (t : Tree) : Option W :=
  let e : HaleTrace.Env :=
    ⟨fun r => if r = i then x else if r = j then y else 0, fun _ => z, fun _ => 0⟩
  let rec go : Tree → (Nat → Nat) → Nat → Option W
    | .ret v, w, _ => some (v.eval 0 w e)
    | .step (.load _ n) rest, w, k => go rest (fun s => if s = k then n else w s) (k+1)
    | _, _, _ => none
  go t (fun _ => 8) 0

private def sys (code : List Nat) (x y z : W) : Option W :=
  answer x y z 7 6 (followSysV 0 [] [] (code ++ [0xc3]))
private def arm (w : Nat) (x y : W) : Option W :=
  answer x y 0 1 2 (followARM 0 [] [] ((List.range 4).map (fun i => w / 256^i % 256) ++
    [0xc0,0x03,0x5f,0xd6]))

-- mov eax,edi, then add, or, and, sub with [rsi]: 32 bits, the rest clear.
example : [0x03,0x0b,0x23,0x2b].map (fun op =>
    sys [0x89,0xf8,op,0x06] 0xffffffff0000000f 64 0x1ffffffff) =
    [some 0xe, some 0xffffffff, some 0xf, some 0x10] := by decide +kernel
-- mov eax,[rsi] and movzx eax, byte ptr [rsi].
example : [sys [0x8b,0x06] 0 64 0xffffffff80000001, sys [0x0f,0xb6,0x06] 0 64 0x1ff] =
    [some 0x80000001, some 0xff] := by decide +kernel
-- mov rax,rdi, then and eax,imm32; and rax,signext(imm32).
example : [
    sys [0x48,0x89,0xf8,0x25,0xff,0x0f,0,0] 0xfffffffffffff123 0 0,
    sys [0x48,0x89,0xf8,0x25,0,0,0,0x80] 0xffffffff80000001 0 0,
    sys [0x48,0x89,0xf8,0x48,0x25,0xff,0x0f,0,0] 0xfffffffffffff123 0 0,
    sys [0x48,0x89,0xf8,0x48,0x25,0,0,0,0x80] 0xffffffff80000001 0 0
  ] = [some 0x123, some 0x80000000, some 0x123, some 0xffffffff80000000] := by decide +kernel
-- and edi,imm32; mov rax,rdi.
example : sys [0x81,0xe7,0xff,0x0f,0,0,0x48,0x89,0xf8] 0xfffffffffffff123 0 0 = some 0x123 := by
  decide +kernel

-- smull, umull, smaddl and umaddl x0,w1,w2 (,x1), and madd x0,x1,x2,x1.
example : [0x9b227c20,0x9ba27c20,0x9b220420,0x9ba20420,0x9b020420].map
    (arm · 0x5ffffffff 0x700000002) =
    [some (BitVec.ofInt 64 (-2)), some 0x1fffffffe, some 0x5fffffffd, some 0x7fffffffd,
     some (0x5ffffffff * 0x700000002 + 0x5ffffffff)] := by decide +kernel
-- msub, smsubl and umsubl x0,w1/x1,w2/x2,x1: x1 - x1 * x2.
example : [0x9b028420,0x9b228420,0x9ba28420].map (arm · 5 7) =
    [some (BitVec.ofInt 64 (-30)), some (BitVec.ofInt 64 (-30)), some (BitVec.ofInt 64 (-30))] := by
  decide +kernel

/-! A base with a scaled index. The address is part of the event. -/

private def reads (code : List Nat) : Tree := followSysV 0 [] [] (code ++ [0xc3])
private def readsARM (w : Nat) : Tree :=
  followARM 0 [] [] ((List.range 4).map (fun i => w / 256^i % 256) ++ [0xc0,0x03,0x5f,0xd6])
private def eq : Tree → Tree → Bool
  | .step e t, .step f u => e == f && eq t u
  | .ret a, .ret b => a == b
  | .stuck i, .stuck j => i == j
  | _, _ => false
private def loaded (a : Term) (t : Tree) : Bool := eq t (.step (.load a 8) (.ret (.read 0)))

-- mov rax,[rdi+rsi*8]; the same with +16 and with -256 (disp32);
-- mov rax,[rdi+rsi]; mov rax,[r8+r9*8].
example : loaded (.add (.arg 7) (.shl (.arg 6) 3)) (reads [0x48,0x8b,0x04,0xf7]) &&
    loaded (.plus (.add (.arg 7) (.shl (.arg 6) 3)) 16) (reads [0x48,0x8b,0x44,0xf7,0x10]) &&
    loaded (.plus (.add (.arg 7) (.shl (.arg 6) 3)) (-256))
      (reads [0x48,0x8b,0x84,0xf7,0x00,0xff,0xff,0xff]) &&
    loaded (.add (.arg 7) (.arg 6)) (reads [0x48,0x8b,0x04,0x37]) &&
    loaded (.add (.arg 8) (.shl (.arg 9) 3)) (reads [0x4b,0x8b,0x04,0xc8]) := by decide +kernel
-- mov [rdi+rsi*8],rdx; mov rax,rdx.
example : eq (reads [0x48,0x89,0x14,0xf7,0x48,0x89,0xd0])
    (.step (.store (.add (.arg 7) (.shl (.arg 6) 3)) 8 (.arg 2)) (.ret (.arg 2))) := by decide +kernel
-- An index with no base, and the stack pointer as the base of one, are
-- not read.
example : eq (reads [0x48,0x8b,0x04,0xf5,0,0,0,0]) (.stuck 0) &&
    eq (reads [0x48,0x8b,0x04,0xf4]) (.stuck 0) := by decide +kernel
-- ldr x0,[x1,x2,lsl #3]. Unscaled, with a halfword index and with a
-- zero-extended one it is not read.
example : loaded (.add (.arg 1) (.shl (.arg 2) 3)) (readsARM 0xf8627820) := by decide +kernel
example : [0xf8626820,0xf862d820,0xf8625820].map (fun w => eq (readsARM w) (.stuck 0)) =
    [true,true,true] := by decide +kernel
-- str x2,[x1,x0,lsl #3], and the zero register stored the same way.
example : [(0xf8207822, Term.arg 2), (0xf820783f, .lit 0)].all (fun (w, v) => eq (readsARM w)
    (.step (.store (.add (.arg 1) (.shl (.arg 0) 3)) 8 v) (.ret (.arg 0)))) = true := by
  decide +kernel

-- mov rax,-1 as a sign-extended literal; mov rax,rdi; xor rax,7; the
-- same with -8.
example : [
    sys [0x48,0xc7,0xc0,0xff,0xff,0xff,0xff] 0 0 0,
    sys [0x48,0xc7,0xc0,0x05,0,0,0] 0 0 0,
    sys [0x48,0x89,0xf8,0x48,0x83,0xf0,0x07] 5 0 0,
    sys [0x48,0x89,0xf8,0x48,0x83,0xf0,0xf8] 5 0 0
  ] = [some (-1), some 5, some 2, some (-3)] := by decide +kernel

/-! A comparison with a negative literal, on both sides of it: the word
    returned is 1 where the jump is taken. -/

private def taken (x : W) (t : Tree) (r : Nat) : Option Bool :=
  let e : HaleTrace.Env := ⟨fun i => if i = r then x else 0, fun _ => 0, fun _ => 0⟩
  match t with
  | .branch c (.ret (.lit 1)) (.ret (.lit 0)) => some (c.holds 0 (fun _ => 8) e)
  | .branch c (.ret (.lit 0)) (.ret (.lit 1)) => some !(c.holds 0 (fun _ => 8) e)
  | _ => none
-- cmp rdi,-4; j<cc> to mov eax,1; ret, over mov eax,0; ret.
private def jump (cc : Nat) : Tree :=
  reads [0x48,0x83,0xff,0xfc,cc,6,0xb8,0,0,0,0,0xc3,0xb8,1,0,0,0]
-- cmn x1,#4; b.<cond> over mov x0,#0; ret to mov x0,#1; ret.
private def jumpARM (cond : Nat) : Tree := followARM 0 [] []
  ([0xb100103f, 0x54000060 + cond, 0xd2800000, 0xd65f03c0, 0xd2800020, 0xd65f03c0].flatMap
    fun w => (List.range 4).map fun i => w / 256^i % 256)
-- Signed less: jl and b.lt. Unsigned below: jb and b.lo.
example : [(-5 : W), -4, -3, 0, 3].map (fun x => (taken x (jump 0x7c) 7, taken x (jumpARM 11) 1)) =
    [(some true, some true), (some false, some false), (some false, some false),
     (some false, some false), (some false, some false)] := by decide +kernel
example : [(-5 : W), -4, -3, 0, 3].map (fun x => (taken x (jump 0x72) 7, taken x (jumpARM 3) 1)) =
    [(some true, some true), (some false, some false), (some false, some false),
     (some true, some true), (some true, some true)] := by decide +kernel
