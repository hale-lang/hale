import Artifact
open HaleMachine

-- The interpreter stops making claims where its memory model ends.
-- A load after a store leaves with the store recorded.
-- mov [rdi+8],rsi; mov rax,[rdi]; ret
example : decode [0x48,0x89,0x77,0x08,0x48,0x8b,0x07,0xc3] =
    .leave 4 [(.add (.arg 7) (.lit 8),.arg 6)] := by decide +kernel
-- mov rax,rsp
example : decode [0x48,0x89,0xe0,0xc3] = .leave 0 [] := by decide +kernel

-- A return with a pushed word still on the stack, or with a preserved
-- register changed, satisfies no specification.
example : decode [0x53,0xc3] = .stuck := by decide +kernel
example : decode [0x48,0x89,0xfb,0xc3] = .stuck := by decide +kernel
example : decode [0x53,0x48,0x89,0xfb,0x5b,0xc3] = .ret (.arg 0) [] := by decide +kernel

-- A conditional move or jump needs a recorded comparison, and an
-- arithmetic write drops it. cmp rsi,rdx; add rax,rsi; cmovb rax,rsi
example : decode [0x48,0x0f,0x42,0xc6,0xc3] = .leave 0 [] := by decide +kernel
example : decode [0x48,0x39,0xd6,0x48,0x01,0xf0,0x48,0x0f,0x42,0xc6,0xc3] = .leave 6 [] := by
  decide +kernel

-- cmp rsi,1; adc rsi,0; mov rax,rsi; ret turns a zero size into one.
example (mem : W → W) (ρ : Nat → W) :
    (decode [0x48,0x83,0xfe,0x01,0x48,0x83,0xd6,0x00,0x48,0x89,0xf0,0xc3]).run mem ρ =
      some (.ret (sizeW (ρ 6)) []) := by
  conv => lhs; arg 3; cbv
  simp only [Tree.run, Term.eval, writes, sizeW, List.map]
  grind

-- The linked allocator on one concrete state. The arena at 4096 has
-- its head chunk at 8192 with nothing used.
private def registers : Nat → W := fun r => if r = linkedABI.arena then 4096 else 8
private def chunk (capacity : W) : W → W := fun p =>
  if p = 4096 then 8192 else if p = 8208 then capacity else 0

example : (linkedABI.decode decodedCore).run (chunk 64) registers = some (.ret 8232 [(8200,8)]) := by
  decide +kernel
example : (linkedABI.decode decodedCore).run (chunk 8) registers = some (.ret 8232 [(8200,8)]) := by
  decide +kernel
example : (linkedABI.decode decodedCore).run (chunk 7) registers =
    some (.leave ((linkedABI.decode decodedCore).exit.getD 0) []) := by decide +kernel
example : (linkedABI.decode decodedCore).run (chunk 64) (fun _ => 0) = some (.ret 0 []) := by
  decide +kernel

-- Force a wrong destination without depending on the allocator's
-- register allocation. Even at the correct capacity the writes differ.
example : (decode [0x48,0x89,0x77,0x10,0x48,0x89,0xf0,0xc3]).run (chunk 64)
    (fun r => if r = 7 then 4096 else 8) =
    some (.ret 8 [(4112,8)]) := by decide +kernel

-- A truncated entry cannot refine a successful hit.
example : ¬ checked linkedABI (decodedCore.take 1) ⟨40,8,16⟩ := by
  intro ok
  have h := ok (chunk 64) registers
  exact absurd h (by decide +kernel)

-- AAPCS64. A register move expressed as ADD #0 can precede RET.
-- Writing a nonvolatile register without restoring it is stuck.
example : (Arm.decode [0x20,0x00,0x00,0x91,0xc0,0x03,0x5f,0xd6]).run (fun _ => 0)
    (fun i => if i = 1 then 9 else 5) = some (.ret 9 []) := by decide +kernel
example : Arm.decode [0x33,0x00,0x00,0x91,0xc0,0x03,0x5f,0xd6] = .stuck := by decide +kernel
-- LDP cannot restore two registers from a frame that was never saved.
example : Arm.decode [0xfd,0x7b,0x43,0xa9,0xc0,0x03,0x5f,0xd6] = .leave 0 [] := by
  decide +kernel
-- STP without the matching post-increment leaves SP changed.
example : Arm.decode [0xf8,0x5f,0xbc,0xa9,0xc0,0x03,0x5f,0xd6] = .stuck := by decide +kernel
-- A missing comparison cannot justify a B.LS branch.
example : Arm.decode [0x49,0x05,0x00,0x54] = .leave 0 [] := by decide +kernel
