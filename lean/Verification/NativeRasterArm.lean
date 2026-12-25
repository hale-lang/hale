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

def arm : Target where
  arch im :=
    { registers := 31
      keep := HaleTrace.Arm.preserved
      step := fun pc s =>
        (stepAt im 4 (fun base code => HaleTrace.Arm.step base [] [] code) pc s).orElse
          fun _ => armMore im pc s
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
      ready := fun _ => true }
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
  first := 0
  word im s := (s.get 31).bind fun sp => s.read im sp 8

end Native
end HaleRaster
