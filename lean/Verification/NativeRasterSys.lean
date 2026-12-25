/- The native rendering reader on Linux x86-64: the steps of the x86-64
   command reader on numbers, the x86-64 trace reader in a cell, and
   the calling convention between them. A print call takes its word in
   RSI, with AL zero. -/
namespace HaleRaster
namespace Native

/-- Forms a cell uses that the shared x86-64 reader does not follow.
    They are tried where it refuses, and only in this reading. -/
def sysMore (im : Image) (pc : Nat) (s : State) : Option HaleTrace.Next := do
  let op ← im.fetch (im.start + pc) 1
  if op == 0xa8 then
    -- TEST AL,imm8: the flags of the low byte's bits under the literal
    -- against zero.
    let imm ← im.fetch (im.start + pc + 1) 1
    return .go (pc+2) {s with flags := some ⟨1, .band (s.get 0) (.lit imm), .lit 0, .eq⟩}
  if op == 0x48 || op == 0x49 then
    -- SAR r64,1 and SAR r64,imm8: the word shifted right, with the sign
    -- filled in from the top, as ARM64's ASR. The flags it writes are
    -- not followed.
    let code ← im.fetch (im.start + pc + 1) 1
    let m ← im.fetch (im.start + pc + 2) 1
    guard ((code == 0xd1 || code == 0xc1) && m / 8 == 0x1f)
    let r := m % 8 + (if op == 0x49 then 8 else 0)
    guard (r != 4)
    let (k, len) ← if code == 0xd1 then pure (1, 3) else do
      pure ((← im.fetch (im.start + pc + 3) 1) % 64, 4)
    guard (k > 0)
    let x := s.get r
    let low := HaleTrace.Term.shr x k
    let top := HaleTrace.Term.lit (2^64 - 2^(64 - k))
    return .go (pc+len) {s.put r (.pick 8 .lt x (.lit 0) (.bor low top) low) with
      flags := none, carry := none}
  none

def sys (tls : List (Nat × Nat)) (data : List (Nat × Nat × Nat) := []) : Target where
  arch im :=
    { registers := 16
      keep := HaleTrace.preserved
      step := fun pc s =>
        stepAt im 15 (fun base code => HaleTrace.step base [] [] code) (sysMore im) pc s
      call := fun pc =>
        if im.fetch (im.start + pc) 1 == some 0xe8 then
          (im.fetch (im.start + pc + 1) 4).map fun d =>
            (((im.start + pc + 5 : Nat) : Int) + HaleTrace.signed d 32, pc + 5)
        else none
      first := 7
      printed := fun s => some (s.get 6)
      ready := fun s => fold (s.get 0) == .lit 0
      -- Scalar binary64 arithmetic with VEX prefixes, its constants in
      -- `data`. No XMM register survives a call.
      float := fun pc s f =>
        let fetch := fun i => im.fetch (im.start + i) 1
        (sysFloat im.start data fetch pc s f).orElse fun _ => sysBranch fetch pc s f
      floatKeep := []
      floatCount := 16 }
  initial im :=
    { pc := im.start
      tlsOffsets := tls
      world := {memory := [⟨HaleCommand.stack - 8, 8, some (HaleCommand.saved 16)⟩]}
      regs := (4, HaleCommand.stack - 8) ::
        HaleCommand.Sys.preserved.map fun r => (r, HaleCommand.saved r) }
  stack := 4
  keep := 4 :: HaleCommand.Sys.preserved
  call im s :=
    if im.fetch s.pc 1 == some 0xe8 then
      (im.fetch (s.pc + 1) 4).map fun d =>
        (HaleCommand.offset (s.pc + 5) (HaleCommand.signed d 32), 5)
    else none
  returns im s := im.fetch s.pc 1 == some 0xc3
  step im s := (im.fetch s.pc 1).bind (HaleCommand.Sys.step im s)
  finish im s := HaleCommand.Sys.run im 4096 s
  first := 7
  word _ s := do
    let al ← s.get 0
    guard (al < HaleCommand.queue && al % 256 == 0)
    s.get 6

end Native
end HaleRaster
