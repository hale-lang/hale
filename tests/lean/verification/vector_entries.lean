import Artifact
open HaleTrace HaleTrace.Arrays

/-! Instructions on 128-bit registers, on words. `x` and `y` arrive in
    the first two argument registers and are put into the halves of one
    register as (x,y) and of another as (y,x). One operation follows, and
    then the low or the high half of the first is returned. The expected
    words are what an x86-64 and an ARM64 processor computed from the
    same bytes. -/

private def answer (x y : W) (i j : Nat) (t : Tree) : Option W :=
  let e : HaleTrace.Env :=
    ⟨fun r => if r = i then x else if r = j then y else 0, fun _ => 0, fun _ => 0⟩
  match t with
  | .ret v => some (v.eval 0 (fun _ => 8) e)
  | _ => none
private def bytes (w : Nat) : List Nat := (List.range 4).map fun i => w / 256^i % 256
private def x : W := 0x8000000100000005
private def y : W := 0x00000003ffffffff
private def sys (code : List Nat) : Tree := followSysV 0 [] [64] (code ++ [0xc3])
private def arm (code : List Nat) : Tree := followARM 0 [] [64] ((code ++ [0xd65f03c0]).flatMap bytes)

private def sysHalves (op : List Nat) : Option W × Option W :=
  let start := [0x66,0x48,0x0f,0x6e,0xc7,0x66,0x48,0x0f,0x6e,0xce,
    0x66,0x0f,0x6c,0xc1,0x66,0x0f,0x6c,0xc8] ++ op
  (answer x y 7 6 (sys (start ++ [0x66,0x48,0x0f,0x7e,0xc0])),
   answer x y 7 6 (sys (start ++ [0x66,0x0f,0x6d,0xc0] ++ [0x66,0x48,0x0f,0x7e,0xc0])))

example : ([
  -- paddq
  ([0x66,0x0f,0xd4,0xc1], 9223372058329612292, 9223372058329612292),
  -- psubq
  ([0x66,0x0f,0xfb,0xc1], 9223372023969873926, 9223372049739677690),
  -- pand
  ([0x66,0x0f,0xdb,0xc1], 4294967301, 4294967301),
  -- por
  ([0x66,0x0f,0xeb,0xc1], 9223372054034644991, 9223372054034644991),
  -- pxor
  ([0x66,0x0f,0xef,0xc1], 9223372049739677690, 9223372049739677690),
  -- andps
  ([0x0f,0x54,0xc1], 4294967301, 4294967301),
  -- orps
  ([0x0f,0x56,0xc1], 9223372054034644991, 9223372054034644991),
  -- xorps
  ([0x0f,0x57,0xc1], 9223372049739677690, 9223372049739677690),
  -- punpcklqdq
  ([0x66,0x0f,0x6c,0xc1], 9223372041149743109, 17179869183),
  -- punpckhqdq
  ([0x66,0x0f,0x6d,0xc1], 17179869183, 9223372041149743109),
  -- shufpd 0
  ([0x66,0x0f,0xc6,0xc1,0x00], 9223372041149743109, 17179869183),
  -- shufpd 1
  ([0x66,0x0f,0xc6,0xc1,0x01], 17179869183, 17179869183),
  -- shufpd 2
  ([0x66,0x0f,0xc6,0xc1,0x02], 9223372041149743109, 9223372041149743109),
  -- shufpd 3
  ([0x66,0x0f,0xc6,0xc1,0x03], 17179869183, 9223372041149743109),
  -- pshufd 0xee
  ([0x66,0x0f,0x70,0xc1,0xee], 9223372041149743109, 9223372041149743109),
  -- pshufd 0x44
  ([0x66,0x0f,0x70,0xc1,0x44], 17179869183, 17179869183),
  -- pshufd 0x4e
  ([0x66,0x0f,0x70,0xc1,0x4e], 9223372041149743109, 17179869183),
  -- movlhps
  ([0x0f,0x16,0xc1], 9223372041149743109, 17179869183),
  -- movq
  ([0xf3,0x0f,0x7e,0xc1], 17179869183, 0),
  -- movdqa
  ([0x66,0x0f,0x6f,0xc1], 17179869183, 9223372041149743109),
  -- movups
  ([0x0f,0x10,0xc1], 17179869183, 9223372041149743109),
  -- pxor of a register with itself
  ([0x66,0x0f,0xef,0xc0], 0, 0)
  ] : List (List Nat × W × W)).all (fun (op, lo, hi) =>
    sysHalves op == (some lo, some hi)) = true := by decide +kernel

private def armHalves (op : Nat) : Option W × Option W :=
  let start := [0x9e670020, 0x4e181c40, 0x4e080c41, 0x4e181c21, op]
  (answer x y 1 2 (arm (start ++ [0x4e083c00])), answer x y 1 2 (arm (start ++ [0x4e183c00])))

example : ([
  -- add
  (0x4ee18400, 9223372058329612292, 9223372058329612292),
  -- sub
  (0x6ee18400, 9223372023969873926, 9223372049739677690),
  -- and
  (0x4e211c00, 4294967301, 4294967301),
  -- orr
  (0x4ea11c00, 9223372054034644991, 9223372054034644991),
  -- eor
  (0x6e211c00, 9223372049739677690, 9223372049739677690),
  -- zip1
  (0x4ec13800, 9223372041149743109, 17179869183),
  -- zip2
  (0x4ec17800, 17179869183, 9223372041149743109),
  -- ext
  (0x6e014000, 17179869183, 17179869183),
  -- mov
  (0x4ea11c20, 17179869183, 9223372041149743109),
  -- dup from d[0]
  (0x4e080420, 17179869183, 17179869183),
  -- dup from d[1]
  (0x4e180420, 9223372041149743109, 9223372041149743109),
  -- ins d[0] from d[0]
  (0x6e080420, 17179869183, 17179869183),
  -- ins d[0] from d[1]
  (0x6e084420, 9223372041149743109, 17179869183),
  -- ins d[1] from d[0]
  (0x6e180420, 9223372041149743109, 17179869183),
  -- ins d[1] from d[1]
  (0x6e184420, 9223372041149743109, 9223372041149743109),
  -- addp
  (0x5ef1b820, 9223372058329612292, 0),
  -- movi
  (0x6f00e400, 0, 0),
  -- dup from x1
  (0x4e080c20, 9223372041149743109, 9223372041149743109),
  -- ins d[0] from x2
  (0x4e081c40, 17179869183, 17179869183),
  -- ins d[1] from x1
  (0x4e181c20, 9223372041149743109, 9223372041149743109),
  -- fmov d0,x2
  (0x9e670040, 17179869183, 0)
  ] : List (Nat × W × W)).all (fun (op, lo, hi) =>
    armHalves op == (some lo, some hi)) = true := by decide +kernel

/-! Sixteen bytes of memory are two words, the lower address first. -/

private def eq : Tree → Tree → Bool
  | .step e t, .step f u => e == f && eq t u
  | .ret a, .ret b => a == b
  | .stuck i, .stuck j => i == j
  | _, _ => false
private def stuck : Tree → Option Nat
  | .step _ t => stuck t
  | .stuck n => some n
  | _ => none
/-- Sixteen bytes at `a` copied to `b`, and the low word returned. -/
private def copied (a b : Term) : Tree :=
  .step (.load a 8) (.step (.load (a.offset 8) 8) (.step (.store b 8 (.read 0))
    (.step (.store (b.offset 8) 8 (.read 1)) (.ret (.read 0)))))

-- movdqu xmm0,[rdi]; movups [rdi+16],xmm0; movq rax,xmm0.
example : eq (sys [0xf3,0x0f,0x6f,0x07, 0x0f,0x11,0x47,0x10, 0x66,0x48,0x0f,0x7e,0xc0])
    (copied (.arg 7) (.plus (.arg 7) 16)) := by decide +kernel
-- ldr q0,[x1]; str q0,[x1,#16]; fmov x0,d0, and with ldur and stur.
example : [[0x3dc00020,0x3d800420,0x9e660000],[0x3cc00020,0x3c810020,0x9e660000]].all (fun c =>
    eq (arm c) (copied (.arg 1) (.plus (.arg 1) 16))) := by decide +kernel
-- ldp q0,q1,[x1]; stp q0,q1,[x2]; mov x0,x1: four loads, four stores.
example : eq (arm [0xad400420,0xad000440,0xaa0103e0])
    ([0,1,2,3].foldr (fun (i : Nat) t => .step (.load ((Term.arg 1).offset (8*(i : Int))) 8) t)
      ([0,1,2,3].foldr (fun (i : Nat) t => .step (.store ((Term.arg 2).offset (8*(i : Int))) 8 (.read i)) t)
        (.ret (.arg 1)))) := by decide +kernel
-- movq xmm0,[rdi]; movq [rdi+8],xmm0, and ldr d0,[x1]; str d0,[x1,#8].
example : eq (sys [0xf3,0x0f,0x7e,0x07, 0x66,0x0f,0xd6,0x47,0x08, 0x48,0x89,0xf8])
      (.step (.load (.arg 7) 8) (.step (.store (.plus (.arg 7) 8) 8 (.read 0)) (.ret (.arg 7)))) &&
    eq (arm [0xfd400020,0xfd000420,0xaa0103e0])
      (.step (.load (.arg 1) 8) (.step (.store (.plus (.arg 1) 8) 8 (.read 0)) (.ret (.arg 1)))) := by
  decide +kernel

/-! What is refused, by the place where the reading stops. -/

-- A register nothing has been written to: movups [rdi],xmm1 after a load
-- of xmm0, and str q1 after ldr q0.
example : stuck (sys [0xf3,0x0f,0x6f,0x07, 0x0f,0x11,0x0f]) = some 4 ∧
    stuck (arm [0x3dc00020,0x3d800021]) = some 4 := by decide +kernel
-- A register from before a call of the routine at 64, which leaves the
-- frame alone. RSP is lowered by eight first.
example : stuck (sys [0x48,0x83,0xec,0x08, 0xf3,0x0f,0x6f,0x07, 0xe8,0x33,0,0,0,
    0x0f,0x11,0x07]) = some 13 := by decide +kernel
example : stuck (arm [0xa9bf7bfd,0x3dc00020,0x9400000e,0x3d800020]) = some 12 := by decide +kernel
-- movaps and movdqa of an address that need not be a multiple of 16.
example : stuck (sys [0x0f,0x28,0x07]) = some 0 ∧ stuck (sys [0x66,0x0f,0x6f,0x07]) = some 0 := by
  decide +kernel
-- In the frame the address is known: sub rsp,24; movups xmm0,[rdi];
-- movaps [rsp],xmm0; movaps xmm1,[rsp]; movq rax,xmm1; add rsp,24. At
-- rsp+8 the store would fault.
private def spill (sib : List Nat) : Tree := sys ([0x48,0x83,0xec,0x18, 0x0f,0x10,0x07] ++
  [0x0f,0x29] ++ sib ++ [0x0f,0x28,0x0c,0x24, 0x66,0x48,0x0f,0x7e,0xc8, 0x48,0x83,0xc4,0x18])
example : eq (spill [0x04,0x24])
    (.step (.load (.arg 7) 8) (.step (.load (.plus (.arg 7) 8) 8) (.ret (.read 0)))) := by decide +kernel
example : stuck (spill [0x44,0x24,0x08]) = some 7 := by decide +kernel
-- ldr q8,[x1]: the low half of V8 is the caller's.
example : stuck (arm [0x3dc00028]) = some 0 := by decide +kernel
-- Four words of 32 bits are not two of 64: paddd and add v0.4s.
example : sysHalves [0x66,0x0f,0xfe,0xc1] = (none, none) ∧ armHalves 0x4ea18400 = (none, none) := by
  decide +kernel
