/- System V x86-64 instruction-window stepping for recursive constructor
   workers (`HaleNative.Spine`). Instructions are sliced out of the
   Nat-encoded window one step at a time so kernel checking never walks
   a long byte list. Stack-passed arguments above the return address,
   eight-argument recursive calls, verified read-only PIC jump tables,
   and scalar arithmetic forms emitted for stream workers are read here
   without altering `HaleTrace.step`. -/
namespace HaleNative.Spine.X86
open HaleTrace

/-- At System V x86-64 entry, the fifth and sixth extra worker words
    (seventh and eighth C-ABI arguments) sit above the return address at
    `[RSP+8]` and `[RSP+16]`. -/
def entered : State :=
  { frame := [(8, 8, .arg 500), (16, 8, .arg 501)] }

/-- One decoded x86-64 step inside a worker or copier window. -/
inductive Step where
  | go (pc : Nat) (st : State)
  | fork (c : Test) (yes no : Nat) (st : State)
  | table (arms : List (Test × Nat)) (fallback : Nat) (st : State)
  | events (es : List Event) (pc : Nat) (st : State)
  | done (t : Tree)

private def word64 (d : Int) : Nat := (d % (2^64 : Int)).toNat

private def sliceBytes : Nat → Nat → List Nat
  | 0, _ => []
  | n + 1, w => (w % 256) :: sliceBytes n (w >>> 8)

/-- Read `n` little-endian bytes at `addr` from verified immutable
    `(address, size, bytes)` slices. -/
private def datum (tables : List (Nat × Nat × Nat)) (addr n : Nat) : Option Nat := do
  let (a, _, v) ← tables.find? fun (a, sz, _) => a ≤ addr && addr + n ≤ a + sz
  return (v >>> (8 * (addr - a))) % 2^(8 * n)

private def pushWord (st : State) (v : Term) : Option State := do
  let sp := st.sp - 8
  guard (sp ≥ -4096 && st.saved.all fun e => sp + 8 ≤ e.1 || e.1 + 8 ≤ sp)
  let nonOverlap := st.frame.filter fun e => sp + 8 ≤ e.1 || e.1 + e.2.1 ≤ sp
  return { st with sp, frame := (sp, 8, v) :: nonOverlap }

/-- Indexed SIB operand `[base + index * 2^scale + disp]`:
    `(reg, baseReg, indexReg, scale, disp, nextOffset)`. -/
private def indexed (code : List Nat) (p rex : Nat) :
    Option (Nat × Nat × Nat × Nat × Int × Nat) := do
  let m ← code[p]?
  let b ← code[p + 1]?
  let index := b / 8 % 8 + 8 * (rex / 2 % 2)
  guard (m / 64 < 3 && m % 8 == 4 && index != 4 && b % 8 != 4 && !(m / 64 == 0 && b % 8 == 5))
  let (d, n) ← match m / 64 with
    | 0 => some (0, 2)
    | 1 => (code[p + 2]?).map fun d => (signed d 8, 3)
    | _ => (le32 code (p + 2)).map fun d => (signed d 32, 6)
  return (m / 8 % 8 + 8 * (rex / 4 % 2), b % 8 + 8 * (rex % 2), index, b / 64, d, p + n)

/-- Target addresses a computed jump term can take, paired with the test
    selecting each arm and a trailing unconditional fallback arm. -/
private def places : Term → List (Option Test × Int)
  | .lit n => [(none, signed n 64)]
  | .image a => [(none, a)]
  | .plus b d => (places b).map fun r => (r.1, r.2 + d)
  | .pick bytes rel a b yes rest =>
    match yes with
    | .lit v => (some ⟨bytes, a, b, rel⟩, signed v 64) :: places rest
    | _ => []
  | .add a b =>
    match places a, places b with
    | [(none, x)], ys => ys.map fun r => (r.1, x + r.2)
    | xs, [(none, y)] => xs.map fun r => (r.1, r.2 + y)
    | _, _ => []
  | _ => []

private def splitArms : List (Option Test × Nat) → Option (List (Test × Nat) × Nat)
  | [] => none
  | item :: rest =>
    match item, rest with
    | (none, fallback), [] => some ([], fallback)
    | (some t, target), _ =>
      match splitArms rest with
      | some (arms, fallback) => some ((t, target) :: arms, fallback)
      | none => none
    | _, _ => none

/-- Scalar x86-64 instructions outside `HaleTrace.step` emitted in
    recursive stream workers. Relative positions in `code` start at 0
    and advance `pc`. -/
private def moreSysV (atAddr : Nat) (code : List Nat) (rex p op : Nat) (wide : Bool)
    (pc : Nat) (st : State) : Option Step := do
  if op == 0x0f && code[p + 1]? == some 0x1f then
    if let some (reg, _, _, _, _, next) := indexed code (p + 2) rex then
      guard (reg % 8 == 0)
      return .go (pc + next) st
    let (reg, _, next) ← modrm atAddr code (p + 2) rex 0 st
    guard (reg % 8 == 0)
    return .go (pc + next) st
  if op == 0x6a || op == 0x68 then
    let (d, next) ← if op == 0x6a then (code[p + 1]?).map fun v => (signed v 8, p + 2)
      else (le32 code (p + 1)).map fun v => (signed v 32, p + 5)
    return .go (pc + next) (← pushWord st (.lit (word64 d)))
  if wide && 0xb8 ≤ op && op < 0xc0 then
    -- MOVABS r64, imm64 leaves flags unchanged.
    let r := op - 0xb8 + 8 * (rex % 2)
    guard (r != 4)
    let lo ← le32 code (p + 1)
    let hi ← le32 code (p + 5)
    return .go (pc + p + 9) (st.put r (.lit (lo + 2^32 * hi)))
  if wide && op == 0xf7 then
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    if reg % 8 == 5 then
      -- One-operand IMUL r/m64: signed 128-bit RDX:RAX := RAX * src.
      let src ← match operand with
        | .reg r => do guard (r != 4); some (st.get r)
        | .mem (.frame o) => st.frameSlice o 8
        | .mem _ => none
      let a := st.get 0
      let e := Event.call mulHigh [a, src] []
      let st' := ({ st with site := st.site + 1, flags := none, carry := none }.put
        0 (.mul a src)).put 2 (.result st.site)
      return .events [e] (pc + next) st'
    if reg % 8 == 2 then
      -- One-operand NOT r64: bitwise complement, leaving flags unchanged.
      let .reg r := operand | none
      guard (r != 4)
      return .go (pc + next) (st.put r (.bxor (st.get r) (.lit (2^64 - 1))))
    if reg % 8 == 0 then
      -- TEST r64, sign-extended imm32.
      let (_, operand, next) ← modrm atAddr code (p + 1) rex 4 st
      let .reg r := operand | none
      guard (r != 4)
      let imm ← le32 code next
      let v := Term.band (st.get r) (.lit (word64 (signed imm 32)))
      return .go (pc + next + 4) { st with flags := some ⟨8, v, .lit 0, .eq⟩, carry := none }
    none
  if !wide && op == 0xf7 then
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    if reg % 8 == 2 then
      -- One-operand NOT r32: 32-bit bitwise complement, zero-extended to
      -- 64 bits and leaving flags unchanged.
      let .reg r := operand | none
      guard (r != 4)
      return .go (pc + next) (st.put r (.bxor (st.get r).low32 (.lit (2^32 - 1))))
    guard (reg % 8 == 0)
    let (_, operand, next) ← modrm atAddr code (p + 1) rex 4 st
    let .reg r := operand | none
    guard (r != 4)
    let imm ← le32 code next
    let v := Term.band (st.get r).low32 (.lit imm)
    return .go (pc + next + 4) { st with flags := some ⟨4, v, .lit 0, .eq⟩, carry := none }
  if op == 0x69 || op == 0x6b then
    -- Three-operand IMUL r, r/m, imm32 / imm8.
    let tail := if op == 0x6b then 1 else 4
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex tail st
    guard (reg != 4)
    let d ← if op == 0x6b then (code[next]?).map (signed · 8)
      else (le32 code next).map (signed · 32)
    let imm := Term.lit (if wide then word64 d else (d % (2^32 : Int)).toNat)
    let wrap := if wide then id else Term.low32
    let src ← match operand with
      | .reg r => do guard (r != 4); some (st.get r)
      | .mem (.frame o) => st.frameSlice o (if wide then 8 else 4)
      | .mem _ => none
    let v := wrap (.mul (wrap src) imm)
    return .go (pc + next + tail) { st.put reg v with flags := none, carry := none }
  if op == 0x31 || op == 0x33 then
    -- 32-bit or 64-bit XOR on registers or a frame slot (`HaleTrace.step`
    -- guards `!wide && r == reg` inside `op == 0x31`, falling through here
    -- for distinct registers and 64-bit `0x31`).
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    guard (reg != 4)
    let bytes := if wide then 8 else 4
    let wrap := if wide then id else Term.low32
    match operand with
    | .reg r =>
      guard (r != 4)
      let (dst, src) := if op == 0x31 then (r, reg) else (reg, r)
      let v := if r == reg then Term.lit 0 else wrap (Term.bxor (st.get dst) (st.get src))
      return .go (pc + next) { st.put dst v with flags := some ⟨bytes, v, .lit 0, .eq⟩, carry := none }
    | .mem (.frame o) =>
      guard (op == 0x33)
      let y ← st.frameSlice o bytes
      let v := wrap (Term.bxor (st.get reg) y)
      return .go (pc + next) { st.put reg v with flags := some ⟨bytes, v, .lit 0, .eq⟩, carry := none }
    | .mem _ => none
  if op == 0x30 || op == 0x32 then
    -- Byte XOR r/m8, r8 and r8, r/m8: replaces the destination's low
    -- byte and records equality of that byte with zero.
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    let .reg r := operand | none
    guard (r != 4 && reg != 4 && (rex != 0 || (r < 4 && reg < 4)))
    let (dst, src) := if op == 0x30 then (r, reg) else (reg, r)
    let hi := Term.band (st.get dst) (.lit (2^64 - 256))
    if dst == src then
      return .go (pc + next) { st.put dst hi with flags := some ⟨9, .lit 0, .lit 0, .eq⟩, carry := none }
    let (lhs, rhs) := match st.get dst, st.get src with
      | a@(.read _), b => (a, b)
      | a, b@(.read _) => (b, a)
      | a, b => (a, b)
    let low := Term.band (.bxor lhs rhs) (.lit 255)
    return .go (pc + next) { st.put dst (.bor hi low) with flags := some ⟨9, low, .lit 0, .eq⟩, carry := none }
  if op == 0x3c || (op == 0x80 && (code[p + 1]?).any fun m => m / 64 == 3 && m / 8 % 8 == 7) then
    -- Byte CMP r8, imm8: equality-only record (`bytes = 9` refuses
    -- signed/unsigned order branches on a byte immediate).
    let (r, imm, next) ← if op == 0x3c then
      (code[p + 1]?).map fun imm => (0, imm, p + 2)
    else do
      let m ← code[p + 1]?
      let imm ← code[p + 2]?
      pure (m % 8 + 8 * (rex % 2), imm, p + 3)
    guard (r != 4 && (rex != 0 || r < 4))
    let low := Term.band (st.get r) (.lit 255)
    return .go (pc + next) { st with flags := some ⟨9, low, .lit (imm % 256), .eq⟩, carry := none }
  if op == 0xa8 || (op == 0xf6 && (code[p + 1]?).any fun m => m / 64 == 3 && m / 8 % 8 == 0) then
    -- Byte TEST r8, imm8: equality-only record against zero.
    let (r, imm, next) ← if op == 0xa8 then
      (code[p + 1]?).map fun imm => (0, imm, p + 2)
    else do
      let m ← code[p + 1]?
      let imm ← code[p + 2]?
      pure (m % 8 + 8 * (rex % 2), imm, p + 3)
    guard (r != 4 && (rex != 0 || r < 4))
    let v := Term.band (st.get r) (.lit (imm % 256))
    return .go (pc + next) { st with flags := some ⟨9, v, .lit 0, .eq⟩, carry := none }
  if op == 0x84 then
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    let .reg r := operand | none
    guard (r != 4 && reg != 4 && (rex != 0 || (r < 4 && reg < 4)))
    let v := Term.band (.band (st.get r) (st.get reg)) (.lit 255)
    return .go (pc + next) { st with flags := some ⟨9, v, .lit 0, .eq⟩, carry := none }
  if op == 0x85 then
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    let .reg r := operand | none
    guard (r != 4 && reg != 4)
    let raw := Term.band (st.get r) (st.get reg)
    let v := if wide then raw else raw.low32
    return .go (pc + next) { st with flags := some ⟨if wide then 8 else 4, v, .lit 0, .eq⟩, carry := none }
  if op == 0xa9 then
    let imm ← le32 code (p + 1)
    let litVal := if wide then word64 (signed imm 32) else imm
    let v := Term.band (if wide then st.get 0 else (st.get 0).low32) (.lit litVal)
    return .go (pc + p + 5) { st with flags := some ⟨if wide then 8 else 4, v, .lit 0, .eq⟩, carry := none }
  none

/-- Decode one System V x86-64 instruction at `pc` inside the Nat-encoded
    window `(base, size, bytes)` with verified `.rodata` slices `tables`. -/
def stepWindow (base size bytes : Nat) (tables : List (Nat × Nat × Nat)) (quiet : List Int)
    (pc : Nat) (st : State) : Option Step := do
  guard (pc < size)
  let avail := min 15 (size - pc)
  let code := sliceBytes avail ((bytes >>> (8 * pc)) % 2^120)
  let b0 ← code[0]?
  let atAddr := base + pc
  let inside (off : Int) : Option Nat :=
    let t := (pc : Int) + off
    if 0 ≤ t && t < size then some t.toNat else none
  if b0 == 0xeb then
    return .go (← inside (2 + signed (← code[1]?) 8)) st
  if b0 == 0xe9 then
    let off := 5 + signed (← le32 code 1) 32
    if let some target := inside off then
      return .go target st
    guard (st.callStack.isEmpty && st.sp == 0 && preserved.all fun r => st.get r == .arg r)
    let target : Int := (atAddr : Int) + off
    let slot (i : Nat) : Term :=
      match st.frame.lookup (8 * (i : Int)) with
      | some (8, v) => v
      | _ => .fresh (64 * st.site + 39 + i)
    let args := [7, 6, 2, 1, 8, 9].map st.get ++ [slot 1, slot 2]
    return .done (.step (.call target args []) (.ret (.result st.site)))
  if b0 == 0x74 || b0 == 0x75 || (0x7c ≤ b0 && b0 ≤ 0x7f) then
    let c ← st.flags
    let target ← inside (2 + signed (← code[1]?) 8)
    let c ← if b0 < 0x76 then some { c with rel := .eq } else
      if c.bytes < 4 then none else c.signedOrder (if b0 < 0x7e then .lt else .le)
    return if b0 % 2 == 0 then .fork c target (pc + 2) st else .fork c (pc + 2) target st
  if b0 == 0x72 || b0 == 0x73 || b0 == 0x76 || b0 == 0x77 then
    let t ← st.unsigned (if b0 < 0x74 then .lt else .le)
    let target ← inside (2 + signed (← code[1]?) 8)
    return if b0 % 2 == 0 then .fork t target (pc + 2) st else .fork t (pc + 2) target st
  if b0 == 0x0f && (code[1]?).any fun b => 0x80 ≤ b && b < 0x90 then
    let cc := (← code[1]?) % 16
    let target ← inside (6 + signed (← le32 code 2) 32)
    if cc == 2 || cc == 3 || cc == 6 || cc == 7 then
      let t ← st.unsigned (if cc < 4 then .lt else .le)
      return if cc % 2 == 0 then .fork t target (pc + 6) st else .fork t (pc + 6) target st
    let c ← st.flags
    let c ← if cc == 4 || cc == 5 then some { c with rel := .eq } else
      if 12 ≤ cc && 4 ≤ c.bytes then c.signedOrder (if cc < 14 then .lt else .le) else none
    return if cc % 2 == 0 then .fork c target (pc + 6) st else .fork c (pc + 6) target st
  if b0 == 0xe8 then
    let target : Int := ((atAddr + 5 : Nat) : Int) + signed (← le32 code 1) 32
    guard (!st.near.contains target && st.helpers.isEmpty)
    guard ((st.sp - 8) % 16 == 0)
    -- Six arguments in registers plus the seventh and eighth at `[RSP]` and `[RSP+8]`.
    let slot (i : Nat) : Term :=
      match st.frame.lookup (st.sp + 8 * (i : Int)) with
      | some (8, v) => v
      | _ => (st.saved.lookup (st.sp + 8 * (i : Int))).getD (.fresh (64 * st.site + 40 + i))
    let args := [7, 6, 2, 1, 8, 9].map st.get ++ [slot 0, slot 1]
    let escapes := args.any fun | .frame _ => true | _ => false
    let st1 := st.raise st.sp
    let e := Event.call target args (if escapes then st1.frame else [])
    let regs := (0, Term.result st1.site) ::
      (preserved.map fun r => (r, st1.get r)) ++
      ([1, 2, 6, 7, 8, 9, 10, 11].map fun r => (r, Term.fresh (64 * st1.site + r)))
    let told := st1.exposed || args.any Term.hasFrame
    let kept := if quiet.contains target && !told then st1.frame else []
    return .events [e] (pc + 5)
      { st1 with regs, frame := kept, flags := none, carry := none, site := st1.site + 1,
                 exposed := told, lanes := [], tops := [] }
  let rex := if 0x40 ≤ b0 && b0 < 0x50 then b0 else 0
  let p := if rex == 0 then 0 else 1
  let op ← code[p]?
  let wide := rex ≥ 0x48
  if wide && op == 0x63 then
    -- MOVSXD r64, [tableBase + idx * 4 + disp] for a PIC relative jump table,
    -- or MOVSXD r64, r32 on a register.
    if let some (reg, bReg, idxReg, scale, disp, next) := indexed code (p + 1) rex then
      let .image tableBase := st.get bReg | none
      guard (reg != 4 && scale == 2)
      let (i, e, mBound) ← st.below (st.get idxReg)
      guard (0 < mBound && mBound ≤ 64)
      let first : Int := tableBase + disp - 4 * e
      guard (0 ≤ first && first + 4 * (mBound : Int) < 2^64)
      let ws ← (List.range mBound).mapM fun (k : Nat) => do
        let raw ← datum tables (first + 4 * (k : Int)).toNat 4
        pure (word64 (signed raw 32))
      let last := ws.getLastD 0
      let init := ws.dropLast
      let val := ((List.range init.length).zip init).foldr
        (fun (k, w) rest => .pick 8 .eq i (.lit k) (.lit w) rest) (.lit last)
      return .go (pc + next) (st.put reg val)
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    let .reg r := operand | none
    guard (reg != 4 && r != 4)
    return .go (pc + next) (st.put reg (st.get r).wide)
  if op == 0xff then
    let (reg, operand, next) ← modrm atAddr code (p + 1) rex 0 st
    if reg % 8 == 4 then
      -- Indirect near JMP *r64 through a resolved jump-table expression.
      let .reg r := operand | none
      guard (r != 4)
      let resolved ← (places (st.get r)).mapM fun (optT, addr) => do
        let rel : Int := (word64 addr : Int) - (base : Int)
        guard (0 ≤ rel && rel < size)
        return (optT, rel.toNat)
      match ← splitArms resolved with
      | ([], target) => return .go target st
      | (arms, fallback) => return .table arms fallback st
    if reg % 8 == 6 then
      -- PUSH r/m64 (defaults to 64-bit operand size without REX.W).
      let v ← match operand with
        | .reg r => do guard (r != 4); some (st.get r)
        | .mem (.frame o) => st.frameSlice o 8
        | .mem _ => none
      return .go (pc + next) (← pushWord st v)
  match HaleTrace.step atAddr [] quiet code 0 st with
  | some (.go next st') => return .go (pc + next) st'
  | some (.emit e next st') => return .events [e] (pc + next) st'
  | some (.emit2 e₁ e₂ next st') => return .events [e₁, e₂] (pc + next) st'
  | some (.emits es next st') => return .events es (pc + next) st'
  | some (.done t) => return .done t
  | some (.jump ..) | some (.fork ..) => none
  | none => moreSysV atAddr code rex p op wide pc st

private def windowBytes (code : List Nat) : Nat :=
  code.foldr (fun b n => b % 256 + 256 * n) 0

private def exploreWriterArms (k : Nat → State → Tree) (pc fallback : Nat) :
    List (Test × Nat) → State → Tree
  | [], st' => k fallback st'
  | (c, target) :: rest, st' =>
    if c.hasMarker then .stuck pc
    else
      .branch c
        (k target { st' with facts := (c, true) :: st'.facts })
        (exploreWriterArms k pc fallback rest { st' with facts := (c, false) :: st'.facts })

private def exploreWriter (base size bytes : Nat) (tables : List (Nat × Nat × Nat))
    (quiet : List Int) : Nat → Nat → State → Tree
  | 0, pc, _ => .stuck pc
  | fuel + 1, pc, st =>
    match stepWindow base size bytes tables quiet pc st with
    | none => .stuck pc
    | some (.go pc' st') => exploreWriter base size bytes tables quiet fuel pc' st'
    | some (.events es pc' st') =>
      if es.any Event.hasMarker then .stuck pc
      else es.foldr .step (exploreWriter base size bytes tables quiet fuel pc' st')
    | some (.fork c yes no st') =>
      if c.hasMarker then .stuck pc
      else
        .branch c
          (exploreWriter base size bytes tables quiet fuel yes
            { st' with facts := (c, true) :: st'.facts })
          (exploreWriter base size bytes tables quiet fuel no
            { st' with facts := (c, false) :: st'.facts })
    | some (.table arms fallback st') =>
      exploreWriterArms
        (fun pc' st'' => exploreWriter base size bytes tables quiet fuel pc' st'')
        pc fallback arms st'
    | some (.done t) => if t.hasMarker then .stuck pc else t

/-- Build the System V x86-64 event tree of a framed writer or terminal
    helper window from `entered` (`[RSP+8]`, `[RSP+16]`), listing eight
    call arguments across registers and stack slots and resolving verified
    `.rodata` relative jump tables. -/
def followWriterSysV (base : Nat) (code : List Nat) (tables : List (Nat × Nat × Nat))
    (quiet : List Int) : Tree :=
  exploreWriter base code.length (windowBytes code) tables quiet 512 0 entered

end HaleNative.Spine.X86
