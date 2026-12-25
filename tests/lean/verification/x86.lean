import Artifact

open HaleCommand

-- xorps xmm0,xmm0 clears exactly the low 128 bits. Accept movups to
-- the frame, refuse a wider store and a read of an unrelated register.
private def replayStore (bytes : Nat) : Option Nat := do
  let im : Image := ⟨0,8,bytes,[],[],[],[],[],0,0,[]⟩
  let s : CPU := { pc := 0, regs := [(4,stack-64)] }
  let t ← Sys.step im s (← im.fetch 0 1)
  let u ← Sys.step im t (← im.fetch t.pc 1)
  let c :: _ := u.world.memory | none
  guard (c.address == stack-64 && c.value == some 0)
  return c.width

example : replayStore 0x2404110fc0570f = some 16 := by decide +kernel
example : replayStore 0x240411fcc5c0570f = none := by decide +kernel
example : replayStore 0x240c110fc0570f = none := by decide +kernel
example : replayStore 0x2404110fc1570f = none := by decide +kernel

-- A call owns the stack below RSP and stores its return address at
-- RSP-8. A cell left behind by push and pop is unreadable afterwards.
-- A slot at or above RSP keeps its value.
private def stepsTo (im : Image) : Nat → CPU → Option CPU
  | 0,_ => none
  | fuel+1,s => if s.pc == im.size then some s else do
    stepsTo im fuel (← Sys.step im s (← im.fetch s.pc 1))

private def replayAcross (bytes n : Nat) : Option Nat := do
  let im : Image := ⟨0,n,bytes,[(0x100,.quiet)],[],[],[],[],0,0,[]⟩
  (← stepsTo im 8 { pc := 0, regs := [(0,5),(4,stack-32)] }).get 0

-- mov [rsp+8],rax; call; mov rax,[rsp+8]
example : replayAcross 0x0824448b48000000f6e80824448948 15 = some 5 := by decide +kernel
-- push rax; pop rcx; call; mov rax,[rsp-8]
example : replayAcross 0xf824448b48000000f9e85950 12 = none := by decide +kernel
-- Without the call the popped cell is still inside the red zone.
example : replayAcross 0xf824448b485950 7 = some 5 := by decide +kernel

-- An index of -16 is the word 2^64-16. With a displacement of 32 the
-- load addresses the slot the store just wrote, not another region.
-- mov [rsp+16],rax; mov rcx,-16; mov rax,[rsp+rcx+32]
example : replayAcross 0x200c448b48fffffff0c1c7481024448948 17 = some 5 := by decide +kernel
-- Scaled by eight the same index addresses RSP-128, which nothing
-- stored to. mov rcx,-16; mov rax,[rsp+rcx*8]
example : replayAcross 0xcc048b48fffffff0c1c748 11 = none := by decide +kernel

-- SETcc on a register that holds a runtime address leaves a register
-- with a known low byte and no known word. A call keeps the byte only in
-- a register it preserves, and a new word replaces it.
private def replayByte (bytes n : Nat) (o : Ordering) : Option (Option Ordering × Option Nat) := do
  let im : Image := ⟨0,n,bytes,[(0x100,.quiet)],[],[],[],[],0,0,[]⟩
  let s ← stepsTo im 4 { pc := 0, regs := [(0,handle 0),(3,handle 0),(4,stack-32)], order := some o }
  return (s.order,s.get 3)

-- sete bl; call; test bl,bl
example : [Ordering.eq,.gt].map (replayByte 0xdb84000000f8e8c3940f 10) =
    [some (some .gt,none),some (some .eq,none)] := by decide +kernel
-- sete al; call; test al,al
example : replayByte 0xc084000000f8e8c0940f 10 .eq = none := by decide +kernel
-- sete bl; xor ebx,ebx; test bl,bl
example : replayByte 0xdb84db31c3940f 7 .eq = some (some .eq,some 0) := by decide +kernel
-- test bl,bl of an address, and test bh,bh after sete bl.
example : replayByte 0xdb84 2 .eq = none := by decide +kernel
example : replayByte 0xff84c3940f 5 .eq = none := by decide +kernel

-- Initial-exec TLS. Only the two relocated words are readable. A GOT
-- address is relative to the end of the instruction, not its start.
private def replayTLS (bytes n reg : Nat) : Option Nat := do
  let im : Image := ⟨0,n,bytes,[],[],[],[],[],2^32-32,2^32-16,[]⟩
  let s : CPU :=
    { pc := 0, regs := [(4,stack-32)], order := some .eq,
      tlsOffsets := [(32,queue-32),(40,queue-16)] }
  let t ← stepsTo im 4 s
  guard (if reg == 0 then t.order.isNone else t.order == some .eq)
  t.get reg

-- mov rax,fs:[0]; add rax,[rip+16]. The signed word moves RAX
-- back from the thread pointer. ADD discards the prior comparison.
example : replayTLS 0x100503480000000025048b4864 16 0 = some (thread-32) := by decide +kernel
-- Unmapped slot, register operand and narrow ADD.
example : replayTLS 0x110503480000000025048b4864 16 0 = none := by decide +kernel
example : replayTLS 0xc003480000000025048b4864 12 0 = none := by decide +kernel
example : replayTLS 0x1105030000000025048b4864 15 0 = none := by decide +kernel

-- mov r15,[rip+33]; mov r15,fs:[r15]. MOV preserves the comparison.
-- Reading the wait-frame offset instead must fail the domain check.
example : replayTLS 0x3f8b4d64000000213d8b4c 11 15 = some 0 := by decide +kernel
example : replayTLS 0x3f8b4d64000000193d8b4c 11 15 = none := by decide +kernel
example : replayTLS 0x3f8b4d64000000223d8b4c 11 15 = none := by decide +kernel

-- Here the wait frame is at -16 and the domain at -32. The wait
-- frame must retain a write even at the ARM resolver's domain address.
-- mov rax,fs:[0]; add rax,[rip+16]; mov qword [rax],-1; mov rax,[rax]
private def reloadWaitFrame : Option Nat := do
  let code := 0x008b48ffffffff00c748000000100503480000000025048b4864
  let im : Image := ⟨0,26,code,[],[],[],[],[],2^32-16,2^32-32,[]⟩
  let s : CPU :=
    { pc := 0, regs := [(4,stack-32)], tlsOffsets := [(32,queue-16),(40,queue-32)] }
  (← stepsTo im 5 s).get 0

example : reloadWaitFrame = some (queue-1) := by decide +kernel
