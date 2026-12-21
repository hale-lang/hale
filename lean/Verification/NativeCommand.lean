/- Both native ABIs use the same observation relation and runtime contract
   as Wasm. Distinguish machine words, runtime handles, preserved registers,
   stack locations, thread-local data and relocated image addresses. -/
namespace HaleCommand

structure Image where
  start : Nat
  size : Nat
  code : Nat
  services : List (Nat × Service)
  guards : List (Nat × Nat)
  globals : List Nat
  formats : List Nat
  headers : List Nat
  waitSlot : Nat
  domainSlot : Nat
  layout : Layout

def Image.fetch (im : Image) (pc n : Nat) : Option Nat := do
  guard (im.start ≤ pc && pc+n ≤ im.start+im.size)
  return (im.code >>> (8*(pc-im.start))) % (2^(8*n))

def saved (r : Nat) := 2*queue + r
def stack := 3*queue
def thread := 4*queue
def relocated (a : Nat) := 5*queue + a
def resolver (a : Nat) := 6*queue + a

def signed (v bits : Nat) : Int :=
  if v < 2^(bits-1) then v else (v:Int) - 2^bits

def offset (p : Nat) (d : Int) : Nat := ((p:Int)+d).toNat

/-- A plain word wraps at 64 bits. A symbolic base names a region:
    reduce the offset to a signed 64-bit displacement, as the machine
    does, and refuse a result outside the region of its base. A large
    unsigned index can then never carry a stack address into another
    region's range. -/
def plus (p : Nat) (d : Int) : Option Nat := do
  if p < queue then return (((p:Int)+d) % (queue:Int)).toNat
  let d := signed (d % (queue:Int)).toNat 64
  guard ((p:Int)+d ≥ 0)
  let r := offset p d
  guard ((stack-65536 ≤ p && p ≤ stack && stack-65536 ≤ r && r ≤ stack) ||
         (thread-2^32 ≤ p && p ≤ thread && thread-2^32 ≤ r && r ≤ thread) ||
         (relocated 0 ≤ p && p < resolver 0 && relocated 0 ≤ r && r < resolver 0))
  return r

structure CPU where
  pc : Nat
  world : World := {}
  regs : List (Nat × Nat)
  order : Option Ordering := none
  vector : Option (Nat × Nat) := none
  zeros : List (Nat × Nat) := []
  equalityOnly : Bool := false
  -- Loader-populated initial-exec GOT words, indexed by image address.
  tlsOffsets : List (Nat × Nat) := []
  deriving Repr

def CPU.get (s : CPU) (r : Nat) := s.regs.lookup r
def CPU.put (s : CPU) (r v : Nat) : CPU := {s with regs := (r,v) :: s.regs}

def CPU.read (s : CPU) (im : Image) (p n : Nat) : Option Nat := do
  if p ≥ relocated 0 then
    let a := p-relocated 0
    if n == 8 then
      if let some word := s.tlsOffsets.lookup a then return word
    if im.guards.contains (a,n) then return 0
    if n == 8 && a ≥ 2^32 && (a == im.waitSlot || a == im.domainSlot) then return resolver a
  -- Only the ARM TLV resolver assigns the domain to thread-16. ELF
  -- slots are 32-bit displacements. Sys checks the domain on FS loads,
  -- and an ordinary load at -16 may read a stored Linux wait frame.
  if im.domainSlot ≥ 2^32 && p == thread-16 && n == 8 then return 0
  load p n s.world.memory

def CPU.store (s : CPU) (im : Image) (sp p n v : Nat) : Option CPU := do
  guard ((stack-65536 ≤ sp && sp ≤ p && p+n ≤ stack) ||
    (n == 8 && p == (if im.waitSlot < 2^32 then offset thread (signed im.waitSlot 32) else thread-8) && v == queue-1) ||
    (n == 8 && p ≥ relocated 0 && im.globals.contains (p-relocated 0) &&
      (v == queue || v == handle 0 || sp ≤ v && v < stack)))
  return {s with world := s.world.write p n v}

def CPU.clobber (s : CPU) (keep : List Nat) (value : Option Nat) : CPU :=
  let regs := keep.filterMap fun r => (s.get r).map (r,·)
  let s := {s with regs, order := none, vector := none, zeros := []}
  match value with
  | some v => s.put 0 v
  | none => s

def CPU.call (s : CPU) (im : Image) (addr sp arg : Nat) (mac : Bool)
    (keep : List Nat) : Option CPU := do
  guard (sp % 16 == 0 && stack-65536 ≤ sp && sp ≤ stack)
  let role ← im.services.lookup addr
  -- Arguments are read at or above SP. Nothing below it survives.
  let s := {s with world := s.world.forget (stack-65536) sp}
  if role == .getenv then
    return s.clobber keep (some (saved 64))
  if role == .configure then
    guard (s.get arg == some (saved 64))
    return s.clobber keep none
  if role == .print then
    let fmt ← s.get arg
    guard (fmt ≥ relocated 0 && im.formats.contains (fmt-relocated 0))
    let value ← if mac then s.read im sp 8 else do
      let al ← s.get 0
      guard (al < queue && al%256 == 0)
      s.get 6
    let w ← s.world.observe 8 value im.layout
    return {s.clobber keep none with world := w}
  let args ← match role with
    | .clone => do pure [← s.get arg,← s.get (if mac then 1 else 6)]
    | .transform _ => do
      let p ← s.get arg
      if s.world.firstTextArg role then
        guard (p ≥ relocated 0 && im.formats.contains (p-relocated 0))
        pure [HaleText.input]
      else pure [p]
    | .quiet | .test | .makeQueue | .env => pure []
    | _ => do pure [← s.get arg]
  let (w,v) ← service s.world 8 role args
  return {s.clobber keep v with world := w}

def CPU.finish (s : CPU) (sp expected : Nat) (kept : List Nat) : Option Result := do
  guard (sp == expected && kept.all fun r => s.get r == some (saved r))
  let v ← s.get 0
  guard (v < queue)
  s.world.finish (v % 2^32)

end HaleCommand
