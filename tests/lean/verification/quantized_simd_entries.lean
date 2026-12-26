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

-- Two sibling helper calls on x86-64:
-- 1) Negative control: a helper that reads caller-preserved RBX without saving
--    it (`mov rax, rbx; ret`) cannot leak a preservation marker across two
--    calls with EBX=1 and EBX=2 or collapse their difference `2 - 1` to zero.
example :
    sysExt [] [(0x2000, [0x48, 0x89, 0xd8, 0xc3])]
      [0x55, 0x41, 0x54, 0x53,
       0xbb, 0x01, 0x00, 0x00, 0x00,
       0xe8, 0xf2, 0x0f, 0x00, 0x00,
       0x49, 0x89, 0xc4,
       0xbb, 0x02, 0x00, 0x00, 0x00,
       0xe8, 0xe5, 0x0f, 0x00, 0x00,
       0x4c, 0x29, 0xe0,
       0x5b, 0x41, 0x5c, 0x5d]
      0 0 = none := by decide +kernel

-- 2) Positive two-call sibling regression on x86-64 with different incoming
--    argument values and RBX mutated between calls:
--    Helper 0x2000 (`push rbx; lea rbx, [rsi + 2*rdi]; mov rax, rbx; pop rbx; ret`)
--    computes `2 * rdi + rsi` while saving/restoring RBX.
--    Call 1 passes `(x, 3)` with `RBX = y`; Call 2 mutates `RBX` to `y + 10`
--    and passes `(y + 10, 7)`. Result `(call2 - call1) + RBX = 3*y - 2*x + 34`.
private def sysTwoCallCode : List Nat :=
  [0x55, 0x41, 0x54, 0x53,
   0x48, 0x89, 0xf3,
   0xbe, 0x03, 0x00, 0x00, 0x00,
   0xe8, 0xef, 0x0f, 0x00, 0x00,
   0x49, 0x89, 0xc4,
   0x48, 0x83, 0xc3, 0x0a,
   0x48, 0x89, 0xdf,
   0xbe, 0x07, 0x00, 0x00, 0x00,
   0xe8, 0xdb, 0x0f, 0x00, 0x00,
   0x4c, 0x29, 0xe0,
   0x48, 0x01, 0xd8,
   0x5b, 0x41, 0x5c, 0x5d]

example :
    [sysExt [] [(0x2000, [0x53, 0x48, 0x8d, 0x1c, 0x7e, 0x48, 0x89, 0xd8, 0x5b, 0xc3])]
      sysTwoCallCode 5 4,
     sysExt [] [(0x2000, [0x53, 0x48, 0x8d, 0x1c, 0x7e, 0x48, 0x89, 0xd8, 0x5b, 0xc3])]
      sysTwoCallCode 20 2] = [some 36, some 0] := by decide +kernel

-- Two sibling helper calls on ARM64:
-- 1) Negative control: helper reading X19 without saving (`mov x0, x19; ret`)
--    is refused rather than collapsing `X19 = 1` and `X19 = 2` to zero.
example :
    armExt [] [(0x2000, armWords [0xaa1303e0, 0xd65f03c0])]
      [0xa9be7bfd, 0xa90153f3,
       0xd2800033, 0x940003fd,
       0xaa0003f4,
       0xd2800053, 0x940003fa,
       0xcb140000,
       0xa94153f3, 0xa8c27bfd]
      0 0 = none := by decide +kernel

-- 2) Positive two-call sibling regression on ARM64 with different incoming
--    arguments `(x, 3)` then `(y + 10, 7)` and X19 updated between calls.
private def armTwoCallHelper : List Nat :=
  armWords [0xa9be7bfd, 0xa90153f3, 0x8b010453, 0xaa1303e0,
            0xa94153f3, 0xa8c27bfd, 0xd65f03c0]

private def armTwoCallCode : List Nat :=
  [0xa9be7bfd, 0xa90153f3,
   0xaa0203f3, 0xd2800062, 0x940003fc,
   0xaa0003f4,
   0x91002a73, 0xaa1303e1, 0xd28000e2, 0x940003f7,
   0xcb140000, 0x8b130000,
   0xa94153f3, 0xa8c27bfd]

example :
    [armExt [] [(0x2000, armTwoCallHelper)] armTwoCallCode 5 4,
     armExt [] [(0x2000, armTwoCallHelper)] armTwoCallCode 20 2] =
    [some 36, some 0] := by decide +kernel

-- Caller stack-frame addresses in non-argument registers cannot alias the
-- callee's reset frame across helper calls:
-- 1) ARM64 X7 or X18 holding caller `SP + 16` (`.frame (-16)`, where caller stored 1)
--    into a helper that allocates 16 bytes, stores 2 at its own SP (`.frame (-16)`),
--    and loads X0 from `[X7]` or `[X18]` must be refused (`none`).
example :
    [armExt []
      [(0x2000, armWords [0xd10043ff, 0xd2800048, 0xf90003e8, 0xf94000e0, 0x910043ff, 0xd65f03c0])]
      [0xa9be7bfd, 0x910043e7, 0xd2800028, 0xf9000be8, 0x940003fc, 0xa8c27bfd]
      0 0,
     armExt []
      [(0x2000, armWords [0xd10043ff, 0xd2800048, 0xf90003e8, 0xf9400240, 0x910043ff, 0xd65f03c0])]
      [0xa9be7bfd, 0x910043f2, 0xd2800028, 0xf9000be8, 0x940003fc, 0xa8c27bfd]
      0 0] = [none, none] := by decide +kernel

-- 1b) ARM64 volatile X18 (`r = 18`) is copied into helper calls and clobbered
--     on return rather than falling back to `.arg 18`: setting `X18 = 1` before
--     call 1 and `X18 = 2` before call 2 into `mov x0, x18; ret` yields
--     `2 - 1 = 1` (never collapsing to `0`), and omitting the second write
--     produces a fresh post-call term rather than `0`.
example :
    (armExt [] [(0x2000, armWords [0xaa1203e0, 0xd65f03c0])]
      [0xa9be7bfd, 0xa90153f3,
       0xd2800032, 0x940003fd,
       0xaa0003f4,
       0xd2800052, 0x940003fa,
       0xcb140000,
       0xa94153f3, 0xa8c27bfd]
      0 0 == some 1) &&
    (match followARMExt 0x1000 [] [] [] [(0x2000, armWords [0xaa1203e0, 0xd65f03c0])]
        (armWords [0xa9be7bfd, 0xa90153f3,
                   0xd2800032, 0x940003fd,
                   0xaa0003f4,
                   0x940003fb,
                   0xcb140000,
                   0xa94153f3, 0xa8c27bfd, 0xd65f03c0]) with
     | .ret (.sub (.fresh _) (.lit 1)) => true
     | _ => false) = true := by decide +kernel

-- 2) SysV x86-64 R10 holding caller `RSP + 8` (`.frame (-16)`, where caller stored 1)
--    into a helper that allocates 16 bytes, stores 2 at its own `[RSP]`, and loads
--    RAX from `[R10]` must likewise be refused (`none`) rather than returning `some 2`.
example :
    sysExt []
      [(0x2000, [0x48, 0x83, 0xec, 0x10,
                 0x48, 0xc7, 0x04, 0x24, 0x02, 0x00, 0x00, 0x00,
                 0x49, 0x8b, 0x02,
                 0x48, 0x83, 0xc4, 0x10,
                 0xc3])]
      [0x48, 0x83, 0xec, 0x18,
       0x4c, 0x8d, 0x54, 0x24, 0x08,
       0x48, 0xc7, 0x44, 0x24, 0x08, 0x01, 0x00, 0x00, 0x00,
       0xe8, 0xe9, 0x0f, 0x00, 0x00,
       0x48, 0x83, 0xc4, 0x18]
      0 0 = none := by decide +kernel

-- 3) ARM64 helper using `sub sp, sp, #32` + signed-offset `stp` + post-indexed `ldp`
--    places its callee-save pairs in `s.saved` under `cf.tag`, restores them via
--    post-indexed `ldp x19, x20, [sp], #32`, and refuses an overlapping frame store
--    (`str x1, [sp]`) onto `s.saved`.
example :
    [armExt []
      [(0x2000, armWords [0xd10083ff, 0xa9017bfd, 0xa90053f3, 0xaa0103e0,
                          0xa9417bfd, 0xa8c253f3, 0xd65f03c0])]
      [0xa9bf7bfd, 0x940003ff, 0xa8c17bfd]
      77 0,
     armExt []
      [(0x2000, armWords [0xd10083ff, 0xa9017bfd, 0xa90053f3, 0xf90003e1,
                          0xaa0103e0, 0xa9417bfd, 0xa8c253f3, 0xd65f03c0])]
      [0xa9bf7bfd, 0x940003ff, 0xa8c17bfd]
      77 0] = [some 77, none] := by decide +kernel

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

-- An x86-64 RIP-relative word load (`mov rax, [rip + 0x1000]; ret` at 0x1000)
-- resolves to `.lit` when supplied in `rodata`, and falls through to
-- `.step (.load (.image 0x2007) 8)` when `rodata` is empty (preserving guard-word
-- and table readers).
example :
    (match followSysVExt 0x1000 [] [] [(0x2007, 99)] []
        [0x48, 0x8b, 0x05, 0x00, 0x10, 0x00, 0x00, 0xc3] with
     | .ret (.lit 99) => true
     | _ => false) &&
    (match followSysVExt 0x1000 [] [] [] []
        [0x48, 0x8b, 0x05, 0x00, 0x10, 0x00, 0x00, 0xc3] with
     | .step (.load (.image 0x2007) 8) (.ret (.read 0)) => true
     | _ => false) = true := by decide +kernel

-- Sub-word little-endian reads from an 8-byte stack-frame spill slot:
-- 1) SysV x86-64: `mov [rsp+8], rdi; mov eax, esi; imul eax, [rsp+8];
--    movzbl ecx, byte ptr [rsp+12]; add rax, rcx` reads low 32 bits (`3 * 5 = 15`)
--    and byte +4 (`0x77 = 119`), returning `134`.
-- 2) ARM64: `str x1, [sp, #8]; ldr w2, [sp, #8]; ldr w3, [sp, #12]; add x0, x2, x3`
--    reads low and high 32-bit halves (`3 + 119 = 122`).
-- 3) Over-wide loads (`mov [rsp+8], edi; mov rax, [rsp+8]`), cross-slot loads across
--    two 4-byte spills, and sub-word loads of `.frame` pointers fail closed (`none`).
example :
    [sysExt [] []
      [0x48, 0x83, 0xec, 0x10,
       0x48, 0x89, 0x7c, 0x24, 0x08,
       0x89, 0xf0,
       0x0f, 0xaf, 0x44, 0x24, 0x08,
       0x0f, 0xb6, 0x4c, 0x24, 0x0c,
       0x48, 0x01, 0xc8,
       0x48, 0x83, 0xc4, 0x10]
      0x0000007700000003 0x0000002200000005,
     armExt [] []
      [0xd10043ff, 0xf90007e1, 0xb9400be2, 0xb9400fe3, 0x8b030040, 0x910043ff]
      0x0000007700000003 0,
     sysExt [] []
      [0x48, 0x83, 0xec, 0x10,
       0x89, 0x7c, 0x24, 0x08,
       0x48, 0x8b, 0x44, 0x24, 0x08,
       0x48, 0x83, 0xc4, 0x10]
      7 0,
     sysExt [] []
      [0x48, 0x83, 0xec, 0x10,
       0x89, 0x7c, 0x24, 0x08,
       0x89, 0x74, 0x24, 0x0c,
       0x48, 0x8b, 0x44, 0x24, 0x08,
       0x48, 0x83, 0xc4, 0x10]
      7 9,
     sysExt [] []
      [0x48, 0x83, 0xec, 0x10,
       0x48, 0x8d, 0x44, 0x24, 0x08,
       0x48, 0x89, 0x04, 0x24,
       0x8b, 0x04, 0x24,
       0x48, 0x83, 0xc4, 0x10]
      0 0] = [some 134, some 122, none, none, none] := by decide +kernel
