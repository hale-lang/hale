/- The native rendering reader on macOS ARM64: the steps of the ARM64
   command reader on numbers, the ARM64 trace reader in a cell, and the
   calling convention between them. A print call takes its word at the
   stack pointer. -/
namespace HaleRaster
namespace Native

/-- Forms a cell uses that the shared ARM64 reader does not follow.
    They are tried where it refuses, and only in this reading. -/
def armMore (im : Image) (pc : Nat) (s : State) : Option HaleTrace.Next := do
  let w ← im.fetch (im.start + pc) 4
  let rn := (w >>> 5) % 32
  let rm := (w >>> 16) % 32
  if w &&& 0xffc0fc00 == 0x9340fc00 then
    -- ASR Xd,Xn,#k: the word shifted right, with the sign filled in from
    -- the top. A negative word is the logical shift with its top `k`
    -- bits set, a nonnegative one is the logical shift.
    guard (rn != 31 && w % 32 != 31)
    let k := (w >>> 16) % 64
    let x := s.get rn
    let low := HaleTrace.Term.shr x k
    let top := HaleTrace.Term.lit (2^64 - 2^(64 - k))
    return .go (pc+4) (s.put (w % 32) (.pick 8 .lt x (.lit 0) (.bor low top) low))
  if w &&& 0xffe0fc1f == 0xea00001f then
    -- TST Xn,Xm: the flags of the two words' common bits against zero.
    guard (rn != 31 && rm != 31)
    let v := HaleTrace.Term.band (s.get rn) (s.get rm)
    return .go (pc+4) {s with flags := some ⟨8, v, .lit 0, .eq⟩}
  if w &&& 0xffc0001f == 0xf940001f then
    -- LDR XZR,[Xn,#imm]: a load whose word is dropped. It is still a
    -- load, so it is read only where the reading takes the word for a
    -- guard.
    guard (rn != 31)
    let a := (s.get rn).offset (8 * ((w >>> 10) % 4096 : Nat))
    return .emit (.load a 8) (pc+4) {s with site := s.site + 1}
  if w &&& 0xffe00410 == 0xfa400000 then
    -- CCMP Xn,Xm or Xn,#imm5 with literal flags and a condition, read
    -- where the condition is equality or its negation on known words.
    -- Where it holds the flags are the comparison's. Where it does not
    -- they are the literal ones, written as the comparison of two
    -- literals that leaves exactly those flags.
    let c ← s.flags
    let cond := (w >>> 12) % 16
    let literal := (w >>> 11) % 2 == 1
    guard (cond < 2 && rn != 31 && (literal || rm != 31))
    let holds ← known {c with rel := .eq}
    if holds == (cond == 0) then
      let y := if literal then HaleTrace.Term.lit rm else s.get rm
      return .go (pc+4) (s.subtracted ⟨8, s.get rn, y, .eq⟩)
    let (x, y) ← match w % 16 with
      | 2 => some (2, 1)
      | 6 => some (1, 1)
      | 0 => some (0, 2^63 + 1)
      | 8 => some (0, 1)
      | 10 => some (2^63 + 1, 1)
      | _ => none
    return .go (pc+4) (s.subtracted ⟨8, .lit x, .lit y, .eq⟩)
  none

/-- STP and LDP of two D registers at an offset from a register, on
    numbers. `main` saves the registers its caller expects back and
    restores them: a register is stored as the caller's word for it,
    and a load of such a word is that register's caller's number. A
    pair that holds any other number is not run here. -/
def armFrame (im : Image) (s : CPU) (fl : Floats) : Option (CPU × Floats) := do
  let w ← im.fetch s.pc 4
  let load ← if w &&& 0xffc00000 == 0x6d000000 then pure false
    else if w &&& 0xffc00000 == 0x6d400000 then pure true else none
  let t1 := w % 32
  let rn := (w >>> 5) % 32
  let t2 := (w >>> 10) % 32
  let base ← s.get rn
  let sp ← s.get 31
  -- Both halves' addresses as the command reader forms them: a word
  -- wraps at 64 bits, and an address stays in its base's region.
  let p ← HaleCommand.plus base (8 * HaleTrace.signed ((w >>> 15) % 128) 7)
  let q ← HaleCommand.plus p 8
  let word := fun r => HaleCommand.saved (100 + r)
  if load then
    -- A pair load into one register twice is unpredictable.
    guard (t1 != t2)
    let x ← s.read im p 8
    let y ← s.read im q 8
    let rx ← (List.range 32).find? fun r => word r == x
    let ry ← (List.range 32).find? fun r => word r == y
    return ({s with pc := s.pc + 4}, (fl.set t1 (.saved rx)).set t2 (.saved ry))
  else
    let .saved rx ← fl.read t1 | none
    let .saved ry ← fl.read t2 | none
    let s ← s.store im sp p 8 (word rx)
    let s ← s.store im sp q 8 (word ry)
    return ({s with pc := s.pc + 4}, fl)

def arm : Target where
  arch im :=
    { registers := 31
      keep := HaleTrace.Arm.preserved
      -- The forms only this reading follows are tried before the shared
      -- reader's retry against the whole of `main`, which costs a list
      -- lookup at every byte of the function.
      step := stepAt im 4 (fun base code => HaleTrace.Arm.step base [] [] code) (armMore im)
      call := fun pc =>
        match im.fetch (im.start + pc) 4 with
        | some w =>
          if w >>> 26 == 37 then
            some (((im.start + pc : Nat) : Int) + 4 * HaleTrace.signed (w % 2^26) 26, pc + 4)
          else none
        | none => none
      first := 0
      printed := fun s =>
        match s.frame.lookup s.sp with
        | some (8, t) => some t
        | _ => none
      ready := fun _ => true
      -- Binary64 arithmetic in D registers. A call keeps the low 64
      -- bits of V8 to V15, which are D8 to D15.
      float := fun pc s f => (im.fetch (im.start + pc) 4).bind fun w => armFloat pc w s f
      floatKeep := [8, 9, 10, 11, 12, 13, 14, 15]
      floatCount := 32 }
  initial im :=
    { pc := im.start
      regs := (31, HaleCommand.stack) ::
        HaleCommand.Arm.preserved.map fun r => (r, HaleCommand.saved r) }
  stack := 31
  keep := HaleCommand.Arm.across
  call im s :=
    match im.fetch s.pc 4 with
    | some w =>
      if w >>> 26 == 37 then
        some (HaleCommand.offset s.pc (4 * HaleCommand.signed (w % 67108864) 26), 4)
      else none
    | none => none
  returns im s := im.fetch s.pc 4 == some 0xd65f03c0
  step im s := (im.fetch s.pc 4).bind (HaleCommand.Arm.step im s)
  finish im s := HaleCommand.Arm.run im 4096 s
  floatFrame := armFrame
  floatSaved := [8, 9, 10, 11, 12, 13, 14, 15]
  first := 0
  word im s := (s.get 31).bind fun sp => s.read im sp 8

end Native
end HaleRaster
