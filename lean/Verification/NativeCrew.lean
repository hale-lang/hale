/- The linked code of a command with several workers: a thread's entry,
   the worker's `run` it calls, and the collector's handler.

   A thread's entry stores the worker's own fields and calls `run`. So
   which cells a worker has is read from the code. `run` is followed
   from its first instruction to its return with those fields known: a
   cell is read once, with what changes from cell to cell and the draws'
   answers as inputs, and it ends at the send, whose message is read from
   the frame. The code after a send is read once as the tests it makes.
   The cells of the worker are then the numbers those tests go through. The handler is followed with the words of a
   message as inputs, once with the test of its counter taken and once
   not.

   `quiet` calls are services of the arena, the observer and the thread
   start. After one the registers it may change are unknown, and it is
   given no address in the frame. What such a call does to the words this
   reading follows is an assumption of the theorem: nothing. A `guard` is
   a word of the runtime that reads zero while it is quiescent. -/
namespace HaleRaster
namespace Crew
open HaleWord HaleRaster.Native
open HaleTrace (Event Next)

/-! Inputs that are no register at entry. Registers are below 32 and
    draws start at 1000. -/
def self := 900
def threadWord := 901
def threadGetter := 902
def message := 903
def counted := 904
def word (i : Nat) := 910 + i

structure Policy where
  calls : List Int
  guards : List (Nat × Nat)
  -- Descriptors of thread-local words.
  locals : List Nat
  -- Known words of the locus: offset, bytes and word.
  fields : List (Int × Nat × Sym) := []
  -- The words of the block a function is given the address of.
  block : List Sym := []

/-- A term with the word one load returned replaced. -/
def given (site : Nat) (v : Sym) : Sym → Sym
  | .read s => if s == site then v else .read s
  | .plus b d => (given site v b).offset d
  | .add a b => .add (given site v a) (given site v b)
  | .sub a b => .sub (given site v a) (given site v b)
  | .mul a b => .mul (given site v a) (given site v b)
  | .band a b => .band (given site v a) (given site v b)
  | .bor a b => .bor (given site v a) (given site v b)
  | .bxor a b => .bxor (given site v a) (given site v b)
  | .shl a n => .shl (given site v a) n
  | .shr a n => .shr (given site v a) n
  | .pick n rel a b t f => .pick n rel (given site v a) (given site v b) (given site v t) (given site v f)
  | t => t

/-- The offset of an address from the word `base`, where it has one. -/
def from_ (base : Nat) : Sym → Option Sym
  | .arg r => if r == base then some (.lit 0) else none
  | .plus b d => (from_ base b).map (·.offset d)
  | .add a b => match from_ base a with
    | some x => some (.add x b)
    | none => (from_ base b).map (.add a ·)
  | _ => none

def near (base : Nat) (a : Sym) : Option Int :=
  match (from_ base a).map fold with
  | some (.lit n) => some (HaleTrace.signed n 64)
  | _ => none

/-- The word a load gives, where the policy knows it. -/
def Policy.load (p : Policy) (a : Sym) (n : Nat) : Option Sym :=
  match a with
  | .image x =>
    if x ≥ 0 && p.guards.contains (x.toNat,n) then some (.lit 0)
    else if x ≥ 0 && n == 8 && p.locals.contains x.toNat then some (.arg threadGetter) else none
  | a =>
    match near self a with
    | some o => (p.fields.find? fun f => f.1 == o && f.2.1 == n).map (·.2.2)
    | none =>
      match near message a with
      | some o => if n == 8 && o ≥ 0 && o % 8 == 0 then p.block[(o/8).toNat]? else none
      | none => none

/-- Settle the events of one instruction: a load whose word is known
    makes none, nor does a store to a thread-local word. The events are
    numbered from `site`, and the first number is their count. -/
def Policy.settle (p : Policy) : Nat → Nat → List Event → State → List Event × State
  | 0, _, es, s => (es, s)
  | _, _, [], s => ([], s)
  | m+1, site, .load a n :: es, s =>
    match p.load a n with
    | some v =>
      let g := given site v
      let after := fun
        | .load a n => Event.load (g a) n
        | .store a n x => .store (g a) n (g x)
        | e => e
      p.settle m (site+1) (es.map after)
        {s with regs := s.regs.map fun (r,t) => (r,g t),
                frame := s.frame.map fun (o,n,t) => (o,n,g t),
                saved := s.saved.map fun (o,t) => (o,g t),
                flags := s.flags.map fun c => {c with a := g c.a, b := g c.b},
                carry := s.carry.map fun c => {c with a := g c.a, b := g c.b}}
    | none => let (es,s) := p.settle m (site+1) es s; (.load a n :: es,s)
  | m+1, site, .store a n x :: es, s =>
    if (from_ threadWord a).isSome && !x.hasFrame then p.settle m (site+1) es s
    else let (es,s) := p.settle m (site+1) es s; (.store a n x :: es,s)
  | m+1, site, e :: es, s => let (es,s) := p.settle m (site+1) es s; (e :: es,s)

/-- The registers after a call that is no event. -/
def called (a : Arch) (s : State) (result : Option Sym) : State :=
  {s with regs := (List.range a.registers).map fun r =>
            (r, if a.keep.contains r then s.get r
                else match r == 0, result with
                  | true, some v => v
                  | _, _ => .fresh (100000 + 64*s.site + r)),
          flags := none, carry := none, lanes := [], tops := [], site := s.site+1}

structure Branch where
  distance : Int
  length : Nat
  short : Nat
  code : Nat

/-- What a target adds: how the address of a thread-local word is
    formed, the instructions of a worker that the shared reader does not
    follow, its return, the registers of a call's arguments in order, and
    a call that ends the function. -/
structure Forms where
  more : Image → Policy → Arch → Nat → State → Option Next
  returns : Image → Nat → Bool
  -- A branch at a place: how far it goes from its own start, its length,
  -- and the same instruction with a distance of eight bytes from its end
  -- on x86-64 and from its start on ARM64, which is `short`.
  branch : Image → Nat → Option Branch
  arguments : List Nat
  -- The floating-point instructions of a worker beside those of a cell,
  -- with the data at the addresses the code forms.
  floats : Image → List (Nat × Nat × Nat) → Nat → State → Floats → Option FStep :=
    fun _ _ _ _ _ => none
  -- The floating-point registers a function gives back as it found them.
  saved : List Nat := []

/-- One instruction, read by the shared reader from sixteen bytes at the
    instruction's own address. The reader looks at its code as a list of
    bytes, and the whole function would be a long one. An instruction that
    is no branch does not depend on the code around it. What a branch tests
    does not depend on where it goes, so it is read with a short distance
    in the place of its own. Its target has to lie in the function. -/
def near_ (mk : Image → Arch) (f : Forms) (im : Image) (pc : Nat) (s : State) : Option Next :=
  let at_ := {im with start := im.start+pc}
  match f.branch im pc with
  | none => do
    let n := min 16 (im.size-pc)
    match (mk {at_ with size := n, code := ← im.fetch (im.start+pc) n}).step 0 s with
    | some (.go next s) => some (.go (pc+next) s)
    | some (.fork c yes no s) => some (.fork c (pc+yes) (pc+no) s)
    | some (.emit e next s) => some (.emit e (pc+next) s)
    | some (.emit2 a b next s) => some (.emit2 a b (pc+next) s)
    | some (.emits es next s) => some (.emits es (pc+next) s)
    | r => r
  | some b =>
    let to := (pc:Int) + b.distance
    if to < 0 || to ≥ im.size then none else
    let place := fun n =>
      if n == b.short then some to.toNat else if n == b.length then some (pc+n) else none
    match (mk {at_ with size := b.length+16, code := b.code}).step 0 s with
    | some (.go next s) => (place next).map (.go · s)
    | some (.fork c yes no s) => do return .fork c (← place yes) (← place no) s
    | _ => none

/-- One instruction under the policy. -/
def Policy.step (p : Policy) (f : Forms) (mk : Image → Arch) (im : Image) (pc : Nat) (s : State) :
    Option Next :=
  let a := mk im
  match a.call pc with
  | some (target,next) =>
    if p.calls.contains target && (f.arguments.all fun r => !(s.get r).hasFrame) then
      some (.go next (called a s none))
    else none
  | none =>
    let settled := fun es next s' =>
      match p.settle es.length s.site es s' with
      | ([],s') => Next.go next s'
      | ([e],s') => .emit e next s'
      | (es,s') => .emits es next s'
    match (f.more im p a pc s).orElse fun _ => near_ mk f im pc s with
    | some (.emit e next s') => some (settled [e] next s')
    | some (.emit2 e₁ e₂ next s') => some (settled [e₁,e₂] next s')
    | some (.emits es next s') => some (settled es next s')
    | r => r

/-- The target under a policy, for a function that may only store to its
    frame. A load of a word that is not known gives an unknown word. A
    return stops the reading, as a call that is an event does. -/
def worker (p : Policy) (f : Forms) (mk : Image → Arch) (im : Image)
    (data : List (Nat × Nat × Nat) := []) : Arch :=
  let a := mk im
  {a with
    -- A quiet call leaves only the floating-point registers a call keeps.
    -- The reading tries this before the integer step that takes the call.
    float := fun pc s fl =>
      match a.call pc with
      | some (t,next) =>
        if p.calls.contains t && (f.arguments.all fun r => !(s.get r).hasFrame) then
          let s' := called a s none
          some (.go next s' (fl.calledWith s' a.floatKeep a.floatCount))
        else none
      | none => (f.floats im data pc s fl).orElse fun _ => a.float pc s fl
    step := fun pc s =>
      let quiet := fun es => es.all fun | Event.load .. => true | _ => false
      match p.step f mk im pc s with
      | some (.emit e next s') => if quiet [e] then some (.go next s') else none
      | some (.emits es next s') => if quiet es then some (.go next s') else none
      | r => r
    call := fun pc =>
      if f.returns im pc then some (-1,pc) else
      match a.call pc with
      | some (t,next) => if p.calls.contains t then none else some (t,next)
      | none => none}

/-- A word of the frame. The ARM64 reader keeps a pair that is stored
    through the stack pointer with the saved registers. -/
def held (s : State) (o : Int) : Option Sym :=
  match s.frame.lookup o with
  | some (8,v) => some v
  | some _ => none
  | none => s.saved.lookup o

/-- What the code of a worker is read with: the draw and the send, the
    topic, the draws of a cell, the places cells start at, the data at
    the addresses the code forms, and where the coordinates and then the
    total are in a message. Only the last is not checked by the reading.
    The collector is read with the same list. -/
structure Calls where
  draw : Int
  bound : Nat
  send : Int
  -- The number by which the service finds who gets a message, and the
  -- name it records it under.
  subject : Nat
  topic : String
  draws : Nat
  enters : List Nat
  data : List (Nat × Nat × Nat)
  order : List Nat

/-- The bytes of the image at an address, from the data that is given
    with it. -/
def textAt (data : List (Nat × Nat × Nat)) (x : Int) (n : Nat) : Option (List Nat) :=
  (data.find? fun (a,size,_) => (a:Int) ≤ x && x + n ≤ a + size).map fun (a,_,v) =>
    (List.range n).map fun i => v >>> (8*((x-a).toNat+i)) % 256

def shows (data : List (Nat × Nat × Nat)) (x : Int) (bytes : List Nat) : Bool :=
  textAt data x bytes.length == some bytes

/-- The bytes of a string, with the zero that ends it. -/
def spelled (text : String) : List Nat := text.toUTF8.data.toList.map UInt8.toNat ++ [0]

/-- A function's state at entry, with its first arguments. -/
def entry (a : Arch) (f : Forms) (inputs : List Nat) : State :=
  tidy a {regs := (f.arguments.zip inputs).map fun (r,i) => (r,.arg i)}

/-- Run code whose branches are all on known words, to a call or to the
    first of the places. -/
def straight (a : Arch) (stops : List Nat) :
    Nat → Nat → State → Floats → Option (Nat × State × Floats)
  | 0, _, _, _ => none
  | fuel+1, pc, s, f =>
    if stops.contains pc || (a.call pc).isSome then some (pc,s,f) else
    match a.float pc s f with
    | some (.go next s' f') => straight a stops fuel next (tidy a s') f'
    | some (.fork closed l r taken fall s' f') =>
      (decided closed l r).bind fun b => straight a stops fuel (if b then taken else fall) (tidy a s') f'
    | none =>
    match a.step pc s with
    | some (.go next s') =>
      if scalar s' then straight a stops fuel next (tidy a s') (f.written s') else none
    | some (.fork c yes no s') =>
      (known c).bind fun b => straight a stops fuel (if b then yes else no) (tidy a s') (f.written s')
    | _ => none

/-! ### The cells of a worker

A cell is read once at each place where cells start: a loop has one, and
the compiler makes more where it unrolls the loop. A place is read from
the state it is first come to with, in which each word that may differ
from one cell to the next is an input. A word that is an address, or that
the function has to give back, is the same whenever the code comes to that
place. That is checked each time it does. -/

inductive Place where
  | reg (r : Nat)
  | slot (o : Int) (bytes : Nat)
  | kept (o : Int)
  deriving DecidableEq

def Place.get (s : State) : Place → Option Sym
  | .reg r => some (s.get r)
  | .slot o n => (s.frame.lookup o).bind fun e => if e.1 == n then some e.2 else none
  | .kept o => s.saved.lookup o

/-- The word is an expression over inputs from 200 to 899. -/
def clean : Sym → Bool
  | .arg r => 200 ≤ r && r < 900
  | .lit _ => true
  | .plus b _ | .shl b _ | .shr b _ => clean b
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b => clean a && clean b
  | .pick _ _ a b t f => clean a && clean b && clean t && clean f
  | _ => false

/-- The term of a place where it is the same at every cell. None is an
    input. A word that is not known is an input as well, and so is what a
    register holds of the caller, which the function does not use. -/
def fixed (a : Arch) (s : State) (p : Place) : Option Sym :=
  match (p.get s).map fold with
  | some (.lit n) => match p with
    -- A slot of less than a word is a flag, not a coordinate.
    | .slot _ 8 | .reg _ | .kept _ => none
    | _ => some (.lit n)
  | some (.fresh _) | some (.read _) | none => none
  | some t => match p with
    | .reg r =>
      let mine := match t with | .arg n => n ≥ self && n < 1000 | _ => !clean t && !(drawn t)
      if a.keep.contains r && mine then some t else none
    | _ => if clean t || drawn t then none else some t
where
  /-- Whether a word depends on the answer of a draw or an unknown one. -/
  drawn : Sym → Bool
  | .arg r => r ≥ 1000
  | .fresh _ | .read _ => true
  | .plus b _ | .shl b _ | .shr b _ => drawn b
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b => drawn a || drawn b
  | .pick _ _ a b t f => drawn a || drawn b || drawn t || drawn f
  | _ => false

/-- The places with the terms that are fixed, and the state cells are read
    from. The input of place `i` is `200+i`. -/
structure Loop where
  places : List (Place × Option Sym)
  state : State
  -- The floating-point registers at a cell: a number that is the same
  -- at every cell, or none for an input of the cell under the register's
  -- own number. A caller's number is neither.
  floats : List (Nat × Option Fv) := []
  -- The floating-point side the cell is read with. It is closed: a
  -- register or slot not given here has no number.
  numbers : Floats := {open_ := false}
  -- The frame slots that hold an input number of the cell, by offset.
  slots : List Int := []

/-- `free` are places that hold something else at a later cell. They are
    inputs from the first one on. -/
def loop (a : Arch) (s : State) (free : List Place) (f : Floats := {open_ := false}) : Loop :=
  let all := (List.range a.registers).map .reg ++ s.frame.map (fun e => .slot e.1 e.2.1) ++
    s.saved.map fun e => .kept e.1
  let ps := all.map fun p => (p,if free.contains p then none else fixed a s p)
  let words := ps.zipIdx.map fun ((p,v),i) => (p,v.getD (.arg (200+i)))
  -- Only a register a call keeps can hold a number from one cell to the
  -- next: each cell after the first starts after the send.
  let f := {f with regs := f.regs.filter fun (r,_) => a.floatKeep.contains r}
  let floats := f.regs.filterMap fun (r,v) => match v with
    | .saved _ => none
    | .lit _ => some (r,some v)
    | _ => some (r,none)
  -- A register that holds the caller's number keeps it at each cell, and
  -- that is checked at the next: where a cell writes the register, the
  -- cells are read again with it given no number.
  let given := fun (r : Nat) (v : Fv) => match v with
    | .saved _ | .lit _ => some (r,v)
    | _ => some (r,Fv.entry r)
  -- A slot that holds a constant, or a caller's number, keeps it.
  let kept := fun (v : Fv) => match v with
    | .lit _ | .saved _ => true
    | _ => false
  -- A slot that holds another number is an input of the cell, named by
  -- its offset above the cell's stack pointer as the reader names it.
  -- A slot below the reader's depth has no name of its own, and no
  -- number at a cell.
  let slots := (f.frame.filter fun e => !kept e.2 && e.1 ≥ depth).map (·.1)
  -- Each register a cell starts with is carried over a call or the loop's
  -- way back, which keep its low lane only: its upper lane is not known.
  let regs := f.regs.filterMap fun (r,v) => given r v
  let numbers : Floats :=
    {open_ := false, regs, halves := regs.map (·.1),
     frame := f.frame.filter (kept ·.2) ++ slots.map fun o => (o, Fv.slot (o - depth))}
  let state := tidy a
    { sp := s.sp, site := s.site
      regs := words.filterMap fun | (.reg r,t) => some (r,t) | _ => none
      frame := words.filterMap fun | (.slot o n,t) => some (o,n,t) | _ => none
      saved := words.filterMap fun | (.kept o,t) => some (o,t) | _ => none }
  ⟨ps,state,floats,numbers,slots⟩

def Loop.names (l : Loop) : List Nat := (List.range l.places.length).map (200 + ·)

def Loop.expr (l : Loop) (t : Sym) : Option Expr :=
  let t := fold t
  if clean t then HaleTrace.Term.expr l.names t else none

/-- The fixed places that hold something else in a state. -/
def Loop.lost (l : Loop) (s : State) : List Place :=
  l.places.filterMap fun (p,v) => v.bind fun t =>
    if (p.get s).map fold == some t then none else some p

/-- Whether a state's numbers are those a cell is read with where they are
    the same at every cell: the constants and the caller's numbers. -/
def Loop.kept (l : Loop) (f : Floats) : Bool :=
  (l.numbers.regs.all fun (r,v) => match v with
    | .entry _ => true
    | v => f.read r == some v) &&
  l.numbers.frame.all fun (o,v) => l.slots.contains o || f.frame.lookup o == some v

/-- What the code after a send does: tests on the inputs, and at the end
    the return or the state at the next cell. `α` is that state. -/
inductive After (α : Type) where
  | ended
  | cell (start : Nat) (at_ : α)
  | test (cmp : Cmp) (a b : Expr) (yes no : After α)

def After.starts : After α → List (Nat × α)
  | .ended => []
  | .cell pc s => [(pc,s)]
  | .test _ _ _ yes no => yes.starts ++ no.starts

def After.map (f : Nat → α → Option β) : After α → Option (After β)
  | .ended => some .ended
  | .cell pc s => (f pc s).map (.cell pc)
  | .test c a b yes no => do return .test c a b (← yes.map f) (← no.map f)

def Loop.after (l : Loop) (a : Arch) (enters : List Nat) :
    Nat → Nat → State → Floats → Option (After (State × Floats))
  | 0, _, _, _ => none
  | fuel+1, pc, s, f =>
    if enters.contains pc then some (.cell pc (s,f)) else
    match a.call pc with
    | some (t,_) =>
      if t == -1 then
        match a.step pc s with
        -- Each register a call keeps holds the caller's number again.
        | some (.done (.ret _)) =>
          if a.floatKeep.all fun r => f.read r == some (.saved r) then some .ended else none
        | _ => none
      else none
    | none =>
    -- A test of two numbers between cells has to come out one way.
    match a.float pc s f with
    | some (.go next s' f') => l.after a enters fuel next (tidy a s') f'
    | some (.fork closed x y taken fall s' f') =>
      (decided closed x y).bind fun b => l.after a enters fuel (if b then taken else fall) (tidy a s') f'
    | none =>
    match a.step pc s with
    | some (.go next s') =>
      if scalar s' then l.after a enters fuel next (tidy a s') (f.written s') else none
    | some (.fork c yes no s') =>
      let s' := tidy a s'
      let f := f.written s'
      match known c with
      | some b => l.after a enters fuel (if b then yes else no) s' f
      | none => do
        guard (c.bytes == 8)
        let x ← l.expr c.a
        let y ← l.expr c.b
        return .test c.rel.cmp x y (← l.after a enters fuel yes s' f) (← l.after a enters fuel no s' f)
    | _ => none

def After.go (xs : List (Option W)) : After α → Option (Option (Nat × α))
  | .ended => some none
  | .cell pc s => some (some (pc,s))
  | .test c a b yes no => do
    let x ← value xs a
    let y ← value xs b
    if c.select x y 1 0 = 1 then yes.go xs else no.go xs

/-- What is read at a place: a cell's message and the code after its send,
    or no message where the code from there returns. -/
structure Stop (α : Type) where
  loop : Loop
  words : Option (List Expr)
  after : After α
  -- The word of the message that is a number with its fraction dropped,
  -- and how the cell computes it.
  float : Option (Nat × HaleRaster.Float.Execution) := none

/-- A number between cells, at known words and numbers. It reads no draw. -/
def numValue (xs : List (Option W)) (fs : List (Nat × Rat)) (n : HaleRaster.Float.Num) :
    Option Rat := do
  guard ((numWords n).all fun e => (value (none :: xs) e).isSome)
  n.machine (0 :: xs.map (·.getD 0)) fs

/-- The cells from one place on, to the return. -/
def cells (read : List (Nat × Stop (List (Option Expr) × List (Nat × HaleRaster.Float.Num)))) :
    Nat → Nat → List (Option W) → List (Nat × Rat) → Option (List Cell)
  | 0, _, _, _ => none
  | fuel+1, pc, xs, fs =>
    match read.lookup pc with
    | none => none
    | some ⟨_,none,_,_⟩ => some []
    | some ⟨_,some words,w,float⟩ =>
      let here : Cell := ⟨words,xs,fs,float⟩
      match w.go xs with
      | some none => some [here]
      | some (some (pc,(es,ns))) => do
        let fs' ← ns.mapM fun (r,n) => (numValue xs fs n).map (r,·)
        (cells read fuel pc (es.map fun e => e.bind (value xs)) fs').map (here :: ·)
      | none => none

/-- A cell from its start, and the code after its send. -/
def once (a : Arch) (f : Forms) (im : Image) (c : Calls) (l : Loop) (enter : Nat) :
    Option (Stop (State × Floats)) := do
  -- A cell starts with the numbers of its loop: a constant, a caller's
  -- number, or an input. One it reads that is none of them is refused.
  let (p,s,fl,_) ← Native.drawn a im c.draw c.bound c.draws [] (· == c.send) l.state.sp (c.draws+1) 0
    enter l.state l.numbers 0
  let (_,next) ← a.call p
  let argument := fun i => fold (s.get (f.arguments.getD i 99))
  guard (argument 1 == .lit c.subject)
  let .image topic := argument 2 | none
  guard (shows c.data topic (spelled c.topic) && argument 4 == .lit (8*c.order.length))
  let .frame o := argument 3 | none
  let order := (List.range c.draws).map drawAt ++ l.names
  let held' ← c.order.mapM fun i : Nat => held s (o + 8*i)
  -- Each word of the message is an expression of the inputs, but one may
  -- be a number with its fraction dropped: the code's sum of the draws'
  -- values, scaled and offset.
  let ints := held'.map fun t => HaleTrace.Term.expr order (fold t)
  let float ← match ints.findIdx? (·.isNone) with
    | none => some none
    | some i => do
      guard ((ints.drop (i+1)).all (·.isSome))
      let (scale,offset,sum,shades) ← floatPrint fl (← held'[i]?) c.draws
      let names := drawAt 0 :: l.names
      let forms := shades.eraseDups
      let m : HaleRaster.Float.Execution :=
        { header := [], bound := c.bound, draws := c.draws,
          shades := ← forms.mapM (·.toNum names), shadeOf := shades.map forms.idxOf, sum,
          scale := ← scale.toNum names, offset := ← offset.toNum names, frames := [], exitCode := 0 }
      some (some (i,m))
  let s' := called a s none
  return ⟨l,some (ints.map (·.getD (.lit 0))),
    ← l.after a c.enters 4096 next s' (fl.calledWith s' a.floatKeep a.floatCount),float⟩

/-- Read the places the code comes to. The compiler may keep other code,
    which no path on these words comes to. -/
def explore (a : Arch) (read : Nat → Loop → Option (Stop (State × Floats)))
    (free : List (Nat × Place)) (lost : List Nat := []) :
    Nat → List (Nat × (State × Floats)) → List (Nat × Stop (State × Floats)) →
      Option (List (Nat × Stop (State × Floats)))
  | 0, _, _ => none
  | _+1, [], done => some done
  | fuel+1, (e,(s,f)) :: rest, done =>
    if (done.lookup e).isSome then explore a read free lost fuel rest done else
    let f := {f with regs := f.regs.filter fun (r,_) => !lost.contains r}
    match read e (loop a s (free.filterMap fun (x,p) => if x == e then some p else none) f) with
    | some r => explore a read free lost fuel (r.after.starts ++ rest) ((e,r) :: done)
    | none => none

/-- The words at the next cell, where every fixed one is as it was. -/
def Loop.inputs (l next : Loop) (s : State) (f : Floats) :
    Option (List (Option Expr) × List (Nat × HaleRaster.Float.Num)) := do
  guard (s.sp == next.state.sp && (next.lost s).isEmpty && next.kept f)
  -- The numbers that are inputs of the next cell, over this one's.
  let names := drawAt 0 :: l.names
  let ns ← (next.floats.filterMap fun (r,v) => if v.isNone then some r else none).mapM fun r => do
    pure (r, ← (← f.read r).toNum names)
  let ss ← next.slots.mapM fun o => do
    pure (slotName (o - depth), ← (← f.frame.lookup o).toNum names)
  let ns := ns ++ ss
  return (next.places.map fun (p,v) => if v.isSome then none else (p.get s).bind l.expr, ns)

/-- Read `run`. The code to the first cell is followed on known words.
    The cell ends at the send, whose message is read from the frame. Where
    a place turns out to hold something else at a later cell, the cells
    are read again with that as an input. -/
def worked (a : Arch) (f : Forms) (im : Image) (c : Calls) (fuel : Nat) : Option Worked := do
  -- `run` starts with the caller's numbers in the registers a call keeps,
  -- in their low lanes only: the caller's upper lanes are not known.
  let (p,s,fl) ← straight a c.enters 4096 0 (entry a f [self])
    {open_ := false, regs := f.saved.map fun r => (r,.saved r), halves := f.saved}
  let read := fun e l =>
    match once a f im c l e with
    | some r => some r
    | none => match l.after a [] 4096 e l.state l.numbers with
      | some .ended => some ⟨l,none,.ended,none⟩
      | _ => none
  let all := fun free => explore a read free [] (4*c.enters.length+4) [(p,(s,fl))] []
  let rs ← all []
  let lost := rs.flatMap fun (_,r) => r.after.starts.flatMap fun (e,(s,_)) =>
    match rs.lookup e with
    | some r => (r.loop.lost s).map fun p => (e,p)
    | none => []
  let rs ← if lost.isEmpty then some rs else all lost
  -- The callers' numbers a cell writes over: those registers have none at
  -- the cells.
  let over := rs.flatMap fun (_,r) => r.after.starts.flatMap fun (e,(_,f)) =>
    match rs.lookup e with
    | some r => r.loop.numbers.regs.filterMap fun (x,v) => match v with
      | .saved _ => if f.read x == some v then none else some x
      | _ => none
    | none => []
  let rs ← if over.isEmpty then some rs else
    explore a read lost over.eraseDups (4*c.enters.length+4) [(p,(s,fl))] []
  let rs ← rs.mapM fun (e,r) =>
    (r.after.map fun e (s,f) => (rs.lookup e).bind fun next => r.loop.inputs next.loop s f).map fun w =>
      (e,⟨r.loop,r.words,w,r.float⟩)
  let start ← rs.lookup p
  let first := start.loop.places.map fun (p,v) =>
    match v, (p.get s).map fold with
    | none, some (.lit n) => some (BitVec.ofNat 64 n)
    | _, _ => none
  -- The first cell's numbers are known: they are computed from known words.
  let numbers ← (start.loop.floats.filterMap fun (r,v) => if v.isNone then some r else none).mapM
    fun r => do pure (r, ← (← (← fl.read r).toNum [drawAt 0]).machine [0] [])
  let slots ← start.loop.slots.mapM fun o => do
    pure (slotName (o - depth), ← (← (← fl.frame.lookup o).toNum [drawAt 0]).machine [0] [])
  let numbers := numbers ++ slots
  return ⟨c.bound,c.draws,← cells rs fuel p first numbers⟩

/-! ### The entry of a thread, and the collector's handler -/

/-- What one of these functions does, in order. A load gives the word of
    its number. -/
inductive Act where
  | load (a : Sym) (site : Nat)
  | store (a : Sym) (bytes : Nat) (v : Sym)
  | line (text : Int)
  | print (format : Int) (v : Sym)

inductive Log where
  | ended
  -- The call of a worker's `run`, with the words the locus has then.
  | runs (fields : List (Int × Nat × Sym))
  | act (e : Act) (rest : Log)
  | test (c : HaleTrace.Test) (yes no : Log)

/-- The calls such a function makes, beside the quiet ones. -/
structure Lines where
  run : Int := -2
  line : List Int := []
  print : List Int := []

/-- A store to a known word of the locus gives it its new word. -/
def Policy.stored (p : Policy) (a : Sym) (n : Nat) (v : Sym) : Policy :=
  match near self a with
  -- Any word whose bytes the store meets is gone: a narrower store into
  -- the upper bytes of a field leaves no word of the field known.
  | some o =>
    let rest := p.fields.filter fun f => f.1 + (f.2.1 : Int) ≤ o || o + (n : Int) ≤ f.1
    {p with fields := (o,n,fold v) :: rest}
  | none => p

def follow (mk : Image → Arch) (f : Forms) (im : Image) (c : Lines) : Nat → Policy → Nat → State → Option Log
  | 0, _, _, _ => none
  | fuel+1, p, pc, s =>
    let a := mk im
    let go := fun p pc s => follow mk f im c fuel p pc (tidy a s)
    match (a.call pc).filter fun t => !p.calls.contains t.1 with
    | some (t,next) =>
      let argument := fold (s.get (f.arguments.getD 0 99))
      if t == c.run then if argument == .arg self then some (.runs p.fields) else none
      else match argument with
      | .image x =>
        if c.line.contains t then (go p next (called a s none)).map (.act (.line x))
        else if c.print.contains t && a.ready s then do
          let v ← a.printed s
          (go p next (called a s none)).map (.act (.print x (fold v)))
        else none
      | _ => none
    | none =>
      match p.step f mk im pc s with
      | some (.go next s') => if scalar s' then go p next s' else none
      | some (.emit (.load x 8) next s') => (go p next s').map (.act (.load (fold x) s.site))
      -- A shorter load is no act, and nothing is said of its word.
      | some (.emit (.load ..) next s') => go p next s'
      | some (.emit (.store x n v) next s') =>
        (go (p.stored x n v) next s').map (.act (.store (fold x) n (fold v)))
      | some (.emits [.store x n v,.store y m w] next s') =>
        (go ((p.stored x n v).stored y m w) next s').map fun l =>
          .act (.store (fold x) n (fold v)) (.act (.store (fold y) m (fold w)) l)
      | some (.emits [.load x 8,.store y n v] next s') =>
        (go (p.stored y n v) next s').map fun l =>
          .act (.load (fold x) s.site) (.act (.store (fold y) n (fold v)) l)
      | some (.fork t yes no s') =>
        match known t with
        | some b => go p (if b then yes else no) s'
        | none => do
          return .test {t with a := fold t.a, b := fold t.b} (← go p yes s') (← go p no s')
      | some (.done (.ret _)) => some .ended
      | _ => none

/-- The known words a thread's `run` starts with: the literals its entry
    stored in the locus. -/
def Log.fields : Log → Option (List (Int × Nat × Sym))
  | .runs fs => some (fs.filter fun f => match f.2.2 with | .lit _ => true | _ => false)
  -- A store the entry makes has to be to its locus, at a known offset:
  -- one at another address could be to the locus all the same.
  | .act (.store x _ _) l => if (near self x).isSome then l.fields else none
  | .act (.load ..) l => l.fields
  | _ => none

/-- The header lines of a print, and what follows them. -/
def Log.headed (data : List (Nat × Nat × Nat)) : List String → Log → Option Log
  | [], l => some l
  | text :: rest, .act (.line x) l =>
    let bytes := spelled text
    if !bytes.dropLast.contains 0 && !bytes.contains 10 && shows data x bytes then
      l.headed data rest else none
  | text :: rest, .act (.print x (.lit n)) l =>
    if shows data x decimal && toString (BitVec.ofNat 64 n).toInt == text then
      l.headed data rest else none
  | _, _ => none

/-- The offsets of the words that are printed, one a line, to the end. -/
def Log.printed (data : List (Nat × Nat × Nat)) : Log → Option (List Int)
  | .ended => some []
  | .act (.load x site) (.act (.print fmt (.read r)) l) =>
    if r == site && shows data fmt decimal then do return (← near self x) :: (← l.printed data)
    else none
  | _ => none

/-- Read a message handler that adds one word of the message to one cell,
    counts the message, and prints at a count. -/
def handled (order : List Nat) (data : List (Nat × Nat × Nat)) (header : List String) (counter : Int) :
    Log → Option Handled
  | .act (.load x site) (.act (.store y 8 v) (.act (.store z 8 n) (.test c yes no))) => do
    guard (x == y && near self z == some counter && n == .plus (.arg counted) 1)
    let names := order.map word
    let place ← HaleTrace.Term.expr names (← from_ self x)
    let w ← (List.range order.length).find? fun w =>
      let sent := HaleTrace.Term.arg (names.getD w 0)
      v == .add (.read site) sent || v == .add sent (.read site)
    let .lit expect := c.b | none
    guard (c.a == .plus (.arg counted) 1 && c.bytes == 8 && expect < 2^63)
    let (.eq,last,.ended) := (c.rel,yes,no) | none
    let cells ← (← last.headed data header).printed data
    let base :: _ := cells | none
    guard (cells == (List.range cells.length).map fun (i : Nat) => base + 8*(Int.ofNat i))
    -- The counter is not one of the cells.
    guard (counter + 8 ≤ base || base + 8*cells.length ≤ counter)
    return ⟨place,w,base,cells.length,expect,header⟩
  -- A load that nothing after it uses.
  | .act (.load ..) l => handled order data header counter l
  | _ => none

/-- The words of a runtime that is quiet, and the services that are no
    event of a crew. -/
structure Quiet where
  calls : List Int
  guards : List (Nat × Nat)
  locals : List Nat

/-- One thread: its entry stores the worker's fields and calls `run`,
    which is then read with them. The words at `zero` of the locus are
    zero: it is not quarantined, and nothing asked it to drain. -/
def threaded (mk : Image → Arch) (f : Forms) (q : Quiet) (zero : List Int) (enters runs : Image)
    (c : Calls) (cells : Nat) : Option Worked := do
  let rest := zero.map fun o => (o,8,HaleTrace.Term.lit 0)
  let p : Policy := {calls := q.calls, guards := q.guards, locals := q.locals, fields := rest,
                     block := [.arg self]}
  let log ← follow mk f enters {run := runs.start} 4096 p 0 (entry (mk enters) f [message])
  worked (worker {p with fields := ← log.fields} f mk runs c.data) f runs c (cells+1)

/-- The collector's handler, called with the locus and a message. -/
def collected (mk : Image → Arch) (f : Forms) (q : Quiet) (zero : List Int) (counter : Int)
    (im : Image) (line print : List Int) (data : List (Nat × Nat × Nat)) (order : List Nat)
    (header : List String) : Option Handled := do
  let fields := (counter,8,HaleTrace.Term.arg counted) :: zero.map fun o => (o,8,.lit 0)
  let p : Policy := {calls := q.calls, guards := q.guards, locals := q.locals, fields,
                     block := (List.range order.length).map fun i => .arg (word i)}
  let log ← follow mk f im {line, print} 65536 p 0 (entry (mk im) f [self,message])
  handled order data header counter log

def armForms : Forms where
  saved := [8, 9, 10, 11, 12, 13, 14, 15]
  -- LDR Dt,[Xn,#imm] where Xn holds an address of the image: the eight
  -- bytes the data gives there, as a binary64 number.
  floats im data pc s f := do
    let w ← im.fetch (im.start+pc) 4
    let rd := w % 32
    let rn := (w >>> 5) % 32
    let go := fun (s : State) (f : Floats) => some (FStep.go (pc+4) s f)
    -- STP and LDP Dt1,Dt2,[SP,#imm], signed offset, and STR and LDR
    -- Dt,[SP,#imm]: slots of the frame, through the frame rules of the
    -- integer reader. A caller's number stored this way comes back as it.
    -- (`main`'s own prologue is run on numbers by the cell reader.)
    if (w &&& 0xffc00000 == 0x6d000000 || w &&& 0xffc00000 == 0x6d400000) && rn == 31 then
      let rt2 := (w >>> 10) % 32
      let o := s.sp + 8 * HaleTrace.signed ((w >>> 15) % 128) 7
      if w &&& 0x00400000 == 0 then
        let (s, f) ← f.store s o (← f.read rd)
        let (s, f) ← f.store s (o+8) (← f.read rt2)
        return ← go s f
      else
        let x ← f.load s o
        let y ← f.load s (o+8)
        guard (rd != rt2)
        return ← go s ((f.set rd x).set rt2 y)
    if (w &&& 0xffc00000 == 0xfd000000 || w &&& 0xffc00000 == 0xfd400000) && rn == 31 then
      let o := s.sp + 8 * ((w >>> 10) % 4096 : Nat)
      if w &&& 0x00400000 == 0 then
        let (s, f) ← f.store s o (← f.read rd)
        return ← go s f
      else return ← go s (f.set rd (← f.load s o))
    guard (w &&& 0xffc00000 == 0xfd400000)
    guard (rn != 31)
    let .image base := fold (s.get rn) | none
    let at_ := base + 8 * ((w >>> 10) % 4096 : Nat)
    guard (at_ ≥ 0)
    let bytes ← textAt data at_ 8
    let bits := bytes.foldr (fun b n => n * 256 + b) 0
    return .go (pc+4) s (f.set (w % 32) (.lit (← HaleRound.ofBits bits)))
  more im p a pc s := do
    let w ← im.fetch (im.start+pc) 4
    if w &&& 0xffe0fc00 == 0xf8606800 then
      -- LDR Xt,[Xn,Xm].
      let rn := (w >>> 5) % 32
      let rm := (w >>> 16) % 32
      guard (rn != 31 && rm != 31 && w % 32 != 31)
      let a := fold (.add (s.get rn) (s.get rm))
      guard (!a.hasFrame)
      return ← s.load a 8 (w % 32) (pc+4)
    if w &&& 0x7fffffe0 == 0x2a1f03e0 then
      -- MOV Xd,XZR and MOV Wd,WZR.
      guard (w % 32 != 31)
      return .go (pc+4) (s.put (w % 32) (.lit 0))
    if w &&& 0xffc003e0 == 0xa90003e0 then
      -- STP Xt1,Xt2,[SP,#imm], with the zero register too. The words are
      -- kept as the shared reader keeps them. A word of the frame that is
      -- wholly overwritten is gone.
      let zero := fun r => if r == 31 then HaleTrace.Term.lit 0 else s.get r
      let o := s.sp + 8 * HaleTrace.Arm.field w 15 7
      let other := fun x : Int => x != o && x != o+8
      let frame := s.frame.filter fun e => other e.1 || e.2.1 != 8
      guard (o ≥ s.sp && o + 16 ≤ 0 && frame.all fun e => o + 16 ≤ e.1 || e.1 + e.2.1 ≤ o)
      let saved := (o,zero (w % 32)) :: (o+8,zero ((w >>> 10) % 32)) :: s.saved.filter (other ·.1)
      return .go (pc+4) {s with frame, saved}
    if w &&& 0xffc003e0 == 0xf90003e0 then
      -- STR Xt,[SP,#imm], also over a word that a pair had put there.
      let o := s.sp + 8 * ((w >>> 10) % 4096 : Nat)
      let v := if w % 32 == 31 then HaleTrace.Term.lit 0 else s.get (w % 32)
      return ← {s with saved := s.saved.filter (·.1 != o)}.store (.frame o) 8 v (pc+4)
    guard (w &&& 0xfffffc1f == 0xd63f0000)
    let .image x := s.get 0 | none
    guard (x ≥ 0 && p.locals.contains x.toNat && s.get (w >>> 5 % 32) == .arg threadGetter)
    return .go (pc+4) (called a s (some (.arg threadWord)))
  returns im pc := im.fetch (im.start+pc) 4 == some 0xd65f03c0
  branch im pc := do
    let w ← im.fetch (im.start+pc) 4
    let far := fun lo bits =>
      let own := (w >>> lo) % 2^bits
      some ⟨4 * HaleTrace.signed own bits,4,8,w - own <<< lo + 2 <<< lo⟩
    if w >>> 26 == 5 then far 0 26
    else if w &&& 0xff000010 == 0x54000000 || w &&& 0x7e000000 == 0x34000000 then far 5 19
    else if w &&& 0x7e000000 == 0x36000000 then far 5 14
    else none
  arguments := [0,1,2,3,4,5,6,7]

def sysForms : Forms where
  more im _ _ pc s := do
    let byte := fun i => im.fetch (im.start+pc+i) 1
    if im.fetch (im.start+pc) 9 == some 0x25048b4864 then
      -- MOV RAX,FS:[0]: the thread's own address, whatever is added to it.
      return .go (pc+9) (s.put 0 (.arg threadWord))
    if byte 0 == some 0x6a then
      -- PUSH of a non-negative imm8, an argument on the stack.
      let imm ← byte 1
      guard (imm < 128)
      return .go (pc+2) {s with sp := s.sp-8, saved := (s.sp-8,.lit imm) :: s.saved}
    if byte 0 == some 0x66 || byte 0 == some 0x2e then
      -- Padding: XCHG AX,AX, or a NOP with prefixes that mean nothing.
      if im.fetch (im.start+pc) 2 == some 0x9066 then return .go (pc+2) s
      let n ← (List.range 8).find? fun i => byte i != some 0x66 && byte i != some 0x2e
      guard (im.fetch (im.start+pc+n) 2 == some 0x1f0f)
      let m ← byte (n+2)
      guard (m / 64 == 1 || m / 64 == 2)
      return .go (pc+n+3 + (if m % 8 == 4 then 1 else 0) + (if m / 64 == 1 then 1 else 4)) s
    let rex := match byte 0 with | some b => if b / 16 == 4 then b - 0x40 else 0 | none => 0
    if rex ≥ 8 && byte 1 == some 0xff && (byte 2).any (· ≥ 0xc0) && (byte 3 == some 0x74 || byte 3 == some 0x75 ||
        byte 3 == some 0x0f && (byte 4 == some 0x84 || byte 4 == some 0x85)) then
      -- INC or DEC r64 and then JE or JNE, as one step. The branch takes
      -- whether the result is zero. No comparison is left here either.
      let which ← byte 2
      let r := which % 8 + 8 * (rex % 2)
      guard (r != 4 && which / 8 % 8 < 2)
      let v := (s.get r).offset (if which / 8 % 8 == 0 then 1 else -1)
      let short := byte 3 != some 0x0f
      let next := pc + (if short then 5 else 9)
      let d ← if short then (byte 4).map (HaleTrace.signed · 8)
        else (im.fetch (im.start+pc+5) 4).map (HaleTrace.signed · 32)
      let to := (next:Int) + d
      guard (0 ≤ to && to < im.size)
      let s := {s.put r v with flags := none}
      let zero := (if short then byte 3 else byte 4).any (· % 2 == 0)
      return .fork ⟨8,v,.lit 0,.eq⟩ (if zero then to.toNat else next) (if zero then next else to.toNat) s
    if rex ≥ 8 && byte 1 == some 0x01 && (byte 5).any (fun b => b == 0x48 || b == 0x49) then
      -- ADD r64,r64 and then CMOVS or CMOVNS r64,r64, as one step. The
      -- move takes the sign of the sum. ADD leaves no comparison: a
      -- signed order would need its overflow as well.
      let add ← byte 2
      let rex' ← byte 3
      let move ← byte 6
      guard (add ≥ 0xc0 && byte 4 == some 0x0f && move ≥ 0xc0 && rex' / 8 == 9)
      let r := add % 8 + 8 * (rex % 2)
      let q := add / 8 % 8 + 8 * (rex / 4 % 2)
      let to := move / 8 % 8 + 8 * (rex' / 4 % 2)
      let from_ := move % 8 + 8 * (rex' % 2)
      guard (r != 4 && q != 4 && to != 4 && from_ != 4)
      let sum := HaleTrace.Term.add (s.get r) (s.get q)
      let s := s.put r sum
      let (yes,no) := if byte 5 == some 0x48 then (s.get from_,s.get to) else (s.get to,s.get from_)
      return .go (pc+7) {s.put to (.pick 8 .lt sum (.lit 0) yes no) with flags := none}
    let p := if rex == 0 then 0 else 1
    let op ← byte p
    guard (op == 0x89 || op == 0x03 || op == 0x83)
    let code := (List.range (p+7)).map fun i => (byte i).getD 0
    let (reg,.mem a,next) ← HaleTrace.modrm (im.start+pc) code (p+1) rex 0 s | none
    if op == 0x83 then
      -- CMP of a slot of the frame with a non-negative imm8.
      let .frame _ := a | none
      let imm ← byte next
      guard (reg % 8 == 7 && imm < 128)
      let bytes := if rex ≥ 8 then 8 else 4
      return ← s.fetch a bytes (fun s y => s.subtracted ⟨bytes, y, .lit imm, .eq⟩) (pc+next+1)
    guard (reg != 4)
    if op == 0x03 then
      -- ADD r64,m64.
      guard (rex ≥ 8)
      s.fetch a 8 (fun s y => {s.put reg (.add (s.get reg) y) with flags := none}) (pc+next)
    else
      -- MOV m32,r32 to the frame, which keeps the low half of the register.
      let .frame o := a | none
      guard (rex < 8)
      s.store (.frame o) 4 (fold (s.get reg).low32) (pc+next)
  returns im pc := im.fetch (im.start+pc) 1 == some 0xc3
  branch im pc := do
    let op ← im.fetch (im.start+pc) 1
    let far := fun at_ n => do
      let d ← im.fetch (im.start+pc+at_) n
      let head ← im.fetch (im.start+pc) at_
      return ⟨HaleTrace.signed d (8*n) + at_ + n,at_+n,at_+n+8,head + 8 <<< (8*at_)⟩
    if op == 0xeb || op / 16 == 7 then far 1 1
    else if op == 0xe9 then far 1 4
    else if op == 0x0f && (im.fetch (im.start+pc+1) 1).any (· / 16 == 8) then far 2 4
    else none
  arguments := [7,6,2,1,8,9]

end Crew
end HaleRaster
