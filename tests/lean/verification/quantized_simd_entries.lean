import Artifact
open HaleTrace HaleTrace.Arrays HaleIR HaleIR.Buffer.Source

/-! Direct kernel tests for 64-bit lane SIMD instruction semantics
    (x86-64 SSE2/SSE4.1/AVX2 and ARM64 NEON), immutable `.rodata`
    constant loads, bounded intra-image helper calls, and `storesOnly`
    output-port write confinement. -/

private def evalRet (x y : W) (i j : Nat) (t : Tree) : Option W :=
  let e : HaleTrace.Env :=
    ⟨fun r => if r = i then x else if r = j then y else 0, fun _ => 0, fun _ => 0⟩
  match t with
  | .ret v => some (v.eval 0 (fun _ => 8) e)
  | _ => none

private def sysExt
    (rodata : List (Int × Nat))
    (helpers : List (Int × List Nat))
    (code : List Nat)
    (x y : W) : Option W :=
  evalRet x y 7 6 (followSysVExt 0x1000 [] [] rodata helpers (code ++ [0xc3]))

private def armWords (ws : List Nat) : List Nat :=
  ws.flatMap fun w => (List.range 4).map fun i => w / 256 ^ i % 256

private def armExt
    (rodata : List (Int × Nat))
    (helpers : List (Int × List Nat))
    (ws : List Nat)
    (x y : W) : Option W :=
  evalRet x y 1 2 (followARMExt 0x1000 [] [] rodata helpers (armWords (ws ++ [0xd65f03c0])))

-- SSE4.1 / SSE2: movq xmm0, rdi; pinsrq xmm0, rsi, 1; pmuldq xmm0, xmm0;
-- psrlq xmm0, 2; pextrq rax, xmm0, 1.
-- Lane 1 computes (signext32(y) * signext32(y)) >>> 2.
example :
    sysExt [] []
      [0x66, 0x48, 0x0f, 0x6e, 0xc7,
       0x66, 0x48, 0x0f, 0x3a, 0x22, 0xc6, 0x01,
       0x66, 0x0f, 0x38, 0x28, 0xc0,
       0x66, 0x0f, 0x73, 0xd0, 0x02,
       0x66, 0x48, 0x0f, 0x3a, 0x16, 0xc0, 0x01]
      9 (BitVec.ofInt 64 (-12)) = some 36 := by decide +kernel

-- AVX2 + .rodata:
-- 0x1000: vmovq xmm0, rdi               (5 bytes -> 0x1005)
-- 0x1005: vpbroadcastq ymm1, [rip+0xee] (9 bytes -> next=0x100e, target=0x10fc)
-- 0x100e: vpaddq ymm0, ymm0, ymm1       (4 bytes -> 0x1012)
-- 0x1012: vpsrlvq ymm0, ymm0, [rip+0xe5](9 bytes -> next=0x101b, target=0x1100)
-- 0x101b: vmovq rax, xmm0               (5 bytes)
-- 0x1020: vzeroupper                    (3 bytes)
-- With rodata[0x10fc] = 2^64 - 128 (-128) and rodata[0x1100..0x1118] = [4, 4, 4, 4]:
-- ((200 + (-128)) >>> 4) = 72 >>> 4 = 4.
example :
    sysExt
      [(0x10fc, 2 ^ 64 - 128), (0x1100, 4), (0x1108, 4), (0x1110, 4), (0x1118, 4)]
      []
      [0xc4, 0xe1, 0xf9, 0x6e, 0xc7,
       0xc4, 0xe2, 0x7d, 0x59, 0x0d, 0xee, 0x00, 0x00, 0x00,
       0xc5, 0xfd, 0xd4, 0xc1,
       0xc4, 0xe2, 0xfd, 0x45, 0x05, 0xe5, 0x00, 0x00, 0x00,
       0xc4, 0xe1, 0xf9, 0x7e, 0xc0,
       0xc5, 0xf8, 0x77]
      200 0 = some 4 := by decide +kernel

-- Missing .rodata word refuses the entry (`none`).
example :
    sysExt
      [(0x10fc, 2 ^ 64 - 128)]
      []
      [0xc4, 0xe1, 0xf9, 0x6e, 0xc7,
       0xc4, 0xe2, 0x7d, 0x59, 0x0d, 0xee, 0x00, 0x00, 0x00,
       0xc5, 0xfd, 0xd4, 0xc1,
       0xc4, 0xe2, 0xfd, 0x45, 0x05, 0xe5, 0x00, 0x00, 0x00,
       0xc4, 0xe1, 0xf9, 0x7e, 0xc0,
       0xc5, 0xf8, 0x77]
      200 0 = none := by decide +kernel

-- ARM64 NEON: fmov d0, x1; fmov d1, x2; cmgt v2.2d, v0.2d, v1.2d;
-- bsl v2.16b, v1.16b, v0.16b (min(x1, x2)); ushr v2.2d, v2.2d, #2; umov x0, v2.d[0].
example :
    [armExt [] []
      [0x9e670020, 0x9e670041, 0x4ee13402, 0x6e601c22, 0x6f7e0442, 0x4e083c40]
      40 28,
     armExt [] []
      [0x9e670020, 0x9e670041, 0x4ee13402, 0x6e601c22, 0x6f7e0442, 0x4e083c40]
      12 28] = [some 7, some 3] := by decide +kernel

-- Intra-image private helper call on x86-64:
-- 0x1000: push rbp (55); call 0x2000 (e8 fa 0f 00 00); add rax, 1 (48 83 c0 01); pop rbp (5d); ret
-- Helper 0x2000: lea rax, [rdi + rsi] (48 8d 04 37); ret (c3).
example :
    sysExt [] [(0x2000, [0x48, 0x8d, 0x04, 0x37, 0xc3])]
      [0x55, 0xe8, 0xfa, 0x0f, 0x00, 0x00, 0x48, 0x83, 0xc0, 0x01, 0x5d]
      10 25 = some 36 := by decide +kernel

-- Recursive helper cycle is refused when exceeding bounded call depth 4.
example :
    sysExt [] [(0x2000, [0x55, 0xe8, 0xfa, 0xff, 0xff, 0xff, 0x5d, 0xc3])]
      [0x55, 0xe8, 0xfa, 0x0f, 0x00, 0x00, 0x5d]
      10 25 = none := by decide +kernel

-- Intra-image private helper call on ARM64:
-- 0x1000: stp x29, x30, [sp, #-16]! (0xa9bf7bfd); bl 0x2000 (0x940003ff);
--         add x0, x0, #3 (0x91000c00); ldp x29, x30, [sp], #16 (0xa8c17bfd); ret.
-- Helper 0x2000: add x0, x1, x2, lsl #2 (0x8b020820); ret (0xd65f03c0).
example :
    armExt [] [(0x2000, armWords [0x8b020820, 0xd65f03c0])]
      [0xa9bf7bfd, 0x940003ff, 0x91000c00, 0xa8c17bfd]
      10 20 = some 93 := by decide +kernel

-- Write-confinement check (`storesOnly`): accepts stores to `outPort = 1`
-- and rejects a tree that writes back to input port `0` even when restoring
-- the loaded value.
private def rwShape : HaleIR.Buffer.Shape := ⟨[some 2, some 2], [], []⟩
private def rwRoutine : Routine rwShape :=
  ⟨[], .load 0 (.lit (BitVec.ofNat 64 0))
    (.store 1 (.lit (BitVec.ofNat 64 0)) (.arg 0) (.pure (.result (.arg 0))))⟩
private def goodOutTree : Tree :=
  .step (.load (.plus (.arg 1) 0) 8)
    (.step (.store (.plus (.arg 2) 0) 8 (.read 0))
      (.ret (.read 0)))
private def rogueInputStoreTree : Tree :=
  .step (.load (.plus (.arg 1) 0) 8)
    (.step (.store (.plus (.arg 1) 0) 8 (.read 0))
      (.step (.store (.plus (.arg 2) 0) 8 (.read 0))
        (.ret (.read 0))))

example :
    [HaleTrace.Quantized.storesOnly (s := rwShape) [] [1, 2] 1 rwRoutine goodOutTree,
     HaleTrace.Quantized.storesOnly (s := rwShape) [] [1, 2] 1 rwRoutine rogueInputStoreTree] =
    [true, false] := by decide +kernel
