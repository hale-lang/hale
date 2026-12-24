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
-- mov rax,rdi, then and eax,imm32; and rax,imm32. A literal that the
-- 64-bit form would sign-extend is not read.
example : [
    sys [0x48,0x89,0xf8,0x25,0xff,0x0f,0,0] 0xfffffffffffff123 0 0,
    sys [0x48,0x89,0xf8,0x25,0,0,0,0x80] 0xffffffff80000001 0 0,
    sys [0x48,0x89,0xf8,0x48,0x25,0xff,0x0f,0,0] 0xfffffffffffff123 0 0,
    sys [0x48,0x89,0xf8,0x48,0x25,0,0,0,0x80] 0xffffffff80000001 0 0
  ] = [some 0x123, some 0x80000000, some 0x123, none] := by decide +kernel
-- and edi,imm32; mov rax,rdi.
example : sys [0x81,0xe7,0xff,0x0f,0,0,0x48,0x89,0xf8] 0xfffffffffffff123 0 0 = some 0x123 := by
  decide +kernel

-- smull, umull, smaddl and umaddl x0,w1,w2 (,x1), and madd x0,x1,x2,x1.
example : [0x9b227c20,0x9ba27c20,0x9b220420,0x9ba20420,0x9b020420].map
    (arm · 0x5ffffffff 0x700000002) =
    [some (BitVec.ofInt 64 (-2)), some 0x1fffffffe, some 0x5fffffffd, some 0x7fffffffd,
     some (0x5ffffffff * 0x700000002 + 0x5ffffffff)] := by decide +kernel
-- msub, smsubl and umsubl are not read.
example : [0x9b028420,0x9b228420,0x9ba28420].map (arm · 5 7) = [none,none,none] := by
  decide +kernel
