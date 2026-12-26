/- A linked native command that renders by sampling, read into the
   `Execution` of Raster.lean.

   The start of the runtime, the header lines and the teardown run on
   numbers, with the steps of the native command reader. A cell is
   read once, from its first instruction, with the registers as
   inputs: a call of the draw routine is a new input, a branch on a
   draw is followed on both sides to where they meet, and the call
   that prints the cell's line ends it. What it prints is a sum, and
   each summand reads one draw. The code between cells, which counts
   the loops, is read once as well, as the tests it makes on the
   registers and what it leaves in them, and that is evaluated on the
   registers' numbers after each cell.

   A register that holds an address of the image at the first cell is
   read as that address, and is checked to hold it at every cell. A
   word of the runtime that the image lists as a guard reads zero: that
   is the quiescent runtime the command is read under.

   What is read is the statement. The theorem that uses this file is
   about `main` as it is read here, with the trace reader's meaning of
   an instruction and the command reader's contracts for the runtime's
   routines. Of the steps this file adds of its own, two are proved
   against the meaning of a word: evaluating what is known keeps a
   word's value (`fold_eval`), and the word two sides of a branch are
   joined in has the value of the side the test picks (`joined_eval`).
   The zero of a guard word is the assumption about the runtime. The
   rest, such as where two sides have met and which calls end a cell,
   are definitions, not theorems about a processor. Scalar
   integer code is followed. A vector register, floating-point
   arithmetic and a call of anything but the draw routine and the
   print are refused. -/
namespace HaleRaster
namespace Native
open HaleWord

abbrev Sym := HaleTrace.Term
abbrev State := HaleTrace.State
abbrev CPU := HaleCommand.CPU
abbrev Image := HaleCommand.Image

/-! ### Words that are known -/

/-- A word plus a literal offset, as its two parts. -/
def based : Sym → Sym × Int
  | .plus x d => (x, d)
  | x => (x, 0)

/-- A choice between two words. Where both are one word plus a literal
    each, it is that word plus the choice of the literals: a
    conditional move of a running total is the total plus what the
    condition adds. -/
def chosen (bytes : Nat) (rel : HaleTrace.Rel) (a b t f : Sym) : Sym :=
  if (based t).2 != (based f).2 && (based t).1 == (based f).1 then
    .add (based t).1 (.pick bytes rel a b (.lit ((based t).2 % (2^64 : Int)).toNat)
      (.lit ((based f).2 % (2^64 : Int)).toNat))
  else .pick bytes rel a b t f

theorem based_eval (sp : Nat) (w : Nat → Nat) (e : HaleTrace.Env) (t : Sym) :
    t.eval sp w e = (based t).1.eval sp w e + BitVec.ofInt 64 (based t).2 := by
  cases t <;> simp [based, HaleTrace.Term.eval]

theorem lit_offset (d : Int) :
    BitVec.ofNat 64 (d % (2^64 : Int)).toNat = BitVec.ofInt 64 d := by
  apply BitVec.eq_of_toNat_eq
  simp [BitVec.toNat_ofInt]
  omega

/-- `chosen` has the value of the choice it stands for. -/
theorem chosen_eval (sp : Nat) (w : Nat → Nat) (e : HaleTrace.Env) (bytes : Nat)
    (rel : HaleTrace.Rel) (a b t f : Sym) :
    (chosen bytes rel a b t f).eval sp w e =
      (HaleTrace.Term.pick bytes rel a b t f).eval sp w e := by
  unfold chosen
  split
  · rename_i h
    have same : (based t).1 = (based f).1 := by
      have := (Bool.and_eq_true _ _).mp h
      simpa using this.2
    simp only [HaleTrace.Term.eval, lit_offset]
    rw [based_eval sp w e t, based_eval sp w e f, same]
    by_cases c : rel.test bytes (a.eval sp w e) (b.eval sp w e) = true <;> simp [c]
  · rfl

/-- A term with what is known in it evaluated: an operation of two
    literals is its result, a zero is dropped from a sum, a mask by
    zero is zero, and a choice on two literals is the side it takes. -/
def fold : Sym → Sym
  | .plus b d => match fold b with
    | .lit n => .lit (((n : Int) + d) % (2^64 : Int)).toNat
    | b => b.offset d
  | .add a b => match fold a, fold b with
    | .lit x, .lit y => .lit ((x + y) % 2^64)
    | .lit 0, y => y
    | x, .lit 0 => x
    | x, y => .add x y
  | .sub a b => match fold a, fold b with
    | .lit x, .lit y => .lit ((x % 2^64 + 2^64 - y % 2^64) % 2^64)
    | x, .lit 0 => x
    | x, y => .sub x y
  | .mul a b => match fold a, fold b with
    | .lit x, .lit y => .lit (x * y % 2^64)
    | x, y => .mul x y
  | .band a b => match fold a, fold b with
    | .lit x, .lit y => .lit (x % 2^64 &&& y % 2^64)
    | .lit 0, _ => .lit 0
    | _, .lit 0 => .lit 0
    | x, y => .band x y
  | .bor a b => match fold a, fold b with
    | .lit x, .lit y => .lit (x % 2^64 ||| y % 2^64)
    | .lit 0, y => y
    | x, .lit 0 => x
    | x, y => .bor x y
  | .bxor a b => match fold a, fold b with
    | .lit x, .lit y => .lit (x % 2^64 ^^^ y % 2^64)
    | x, y => .bxor x y
  | .shl a n => match fold a with
    | .lit x => .lit ((x <<< n) % 2^64)
    | x => .shl x n
  | .shr a n => match fold a with
    | .lit x => .lit ((x % 2^64) >>> n)
    | x => .shr x n
  | .pick bytes rel a b t f => match fold a, fold b with
    | .lit x, .lit y =>
      if rel.test bytes (BitVec.ofNat 64 x) (BitVec.ofNat 64 y) then fold t else fold f
    | x, y => chosen bytes rel x y (fold t) (fold f)
  | t => t

/-! What `fold` does to two literals is what the operation does to their
    words, so a folded term has the value of the term. -/

theorem add_lit (x y : Nat) :
    BitVec.ofNat 64 ((x + y) % 2^64) = BitVec.ofNat 64 x + BitVec.ofNat 64 y := by
  apply BitVec.eq_of_toNat_eq; simp [BitVec.toNat_add]

theorem sub_lit (x y : Nat) :
    BitVec.ofNat 64 ((x % 2^64 + 2^64 - y % 2^64) % 2^64) = BitVec.ofNat 64 x - BitVec.ofNat 64 y := by
  apply BitVec.eq_of_toNat_eq; simp [BitVec.toNat_sub]; omega

theorem mul_lit (x y : Nat) :
    BitVec.ofNat 64 (x * y % 2^64) = BitVec.ofNat 64 x * BitVec.ofNat 64 y := by
  apply BitVec.eq_of_toNat_eq; simp [BitVec.toNat_mul, Nat.mul_mod]

theorem and_lit (x y : Nat) :
    BitVec.ofNat 64 (x % 2^64 &&& y % 2^64) = BitVec.ofNat 64 x &&& BitVec.ofNat 64 y := by
  apply BitVec.eq_of_toNat_eq
  simp only [BitVec.toNat_ofNat, BitVec.toNat_and]
  exact Nat.mod_eq_of_lt (Nat.and_lt_two_pow _ (Nat.mod_lt _ (by decide)))

theorem or_lit (x y : Nat) :
    BitVec.ofNat 64 (x % 2^64 ||| y % 2^64) = BitVec.ofNat 64 x ||| BitVec.ofNat 64 y := by
  apply BitVec.eq_of_toNat_eq
  simp only [BitVec.toNat_ofNat, BitVec.toNat_or]
  exact Nat.mod_eq_of_lt (Nat.or_lt_two_pow (Nat.mod_lt _ (by decide)) (Nat.mod_lt _ (by decide)))

theorem xor_lit (x y : Nat) :
    BitVec.ofNat 64 (x % 2^64 ^^^ y % 2^64) = BitVec.ofNat 64 x ^^^ BitVec.ofNat 64 y := by
  apply BitVec.eq_of_toNat_eq
  simp only [BitVec.toNat_ofNat, BitVec.toNat_xor]
  exact Nat.mod_eq_of_lt (Nat.xor_lt_two_pow (Nat.mod_lt _ (by decide)) (Nat.mod_lt _ (by decide)))

theorem shl_lit (x n : Nat) :
    BitVec.ofNat 64 ((x <<< n) % 2^64) = BitVec.ofNat 64 x <<< n := by
  apply BitVec.eq_of_toNat_eq
  simp [BitVec.toNat_shiftLeft, Nat.shiftLeft_eq, Nat.mul_mod]

theorem shr_lit (x n : Nat) :
    BitVec.ofNat 64 ((x % 2^64) >>> n) = BitVec.ofNat 64 x >>> n := by
  apply BitVec.eq_of_toNat_eq
  simp only [BitVec.toNat_ofNat, BitVec.toNat_ushiftRight]
  exact Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt (Nat.shiftRight_le _ _) (Nat.mod_lt _ (by decide : 0 < 2^64)))

theorem plus_lit (n : Nat) (d : Int) :
    BitVec.ofNat 64 (((n : Int) + d) % (2^64 : Int)).toNat = BitVec.ofNat 64 n + BitVec.ofInt 64 d := by
  rw [lit_offset, BitVec.ofInt_add]; simp

theorem offset_eval (sp : Nat) (w : Nat → Nat) (e : HaleTrace.Env) (t : Sym) (d : Int) :
    (t.offset d).eval sp w e = t.eval sp w e + BitVec.ofInt 64 d := by
  unfold HaleTrace.Term.offset
  split
  next o => simp [HaleTrace.Term.eval, BitVec.ofInt_add, BitVec.add_assoc]
  next a => simp [HaleTrace.Term.eval, BitVec.ofInt_add]
  next b k =>
    split
    next h =>
      have h0 : k + d = 0 := by simpa using h
      simp only [HaleTrace.Term.eval]
      rw [BitVec.add_assoc, ← BitVec.ofInt_add, h0]; simp
    next h => simp [HaleTrace.Term.eval, BitVec.ofInt_add, BitVec.add_assoc]
  next => split <;> simp_all [HaleTrace.Term.eval]

theorem zero_lit : BitVec.ofNat 64 0 = 0#64 := rfl

/-- Evaluating what is known keeps a word's value. -/
theorem fold_eval (sp : Nat) (w : Nat → Nat) (e : HaleTrace.Env) (t : Sym) :
    (fold t).eval sp w e = t.eval sp w e := by
  induction t with
  | plus b d ih =>
    simp only [HaleTrace.Term.eval]; rw [← ih]; clear ih; simp only [fold]
    split
    · simp_all only [HaleTrace.Term.eval, plus_lit]
    · rw [offset_eval]
  | add a b iha ihb =>
    simp only [HaleTrace.Term.eval]; rw [← iha, ← ihb]; clear iha ihb; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, add_lit, zero_lit, BitVec.zero_add, BitVec.add_zero]
  | sub a b iha ihb =>
    simp only [HaleTrace.Term.eval]; rw [← iha, ← ihb]; clear iha ihb; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, sub_lit, zero_lit, BitVec.sub_zero]
  | mul a b iha ihb =>
    simp only [HaleTrace.Term.eval]; rw [← iha, ← ihb]; clear iha ihb; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, mul_lit]
  | band a b iha ihb =>
    simp only [HaleTrace.Term.eval]; rw [← iha, ← ihb]; clear iha ihb; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, and_lit, zero_lit, BitVec.zero_and, BitVec.and_zero]
  | bor a b iha ihb =>
    simp only [HaleTrace.Term.eval]; rw [← iha, ← ihb]; clear iha ihb; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, or_lit, zero_lit, BitVec.zero_or, BitVec.or_zero]
  | bxor a b iha ihb =>
    simp only [HaleTrace.Term.eval]; rw [← iha, ← ihb]; clear iha ihb; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, xor_lit]
  | shl a n ih =>
    simp only [HaleTrace.Term.eval]; rw [← ih]; clear ih; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, shl_lit]
  | shr a n ih =>
    simp only [HaleTrace.Term.eval]; rw [← ih]; clear ih; simp only [fold]
    split <;> simp_all only [HaleTrace.Term.eval, shr_lit]
  | pick bytes rel a b t f iha ihb iht ihf =>
    simp only [HaleTrace.Term.eval]; rw [← iha, ← ihb, ← iht, ← ihf]; clear iha ihb iht ihf
    simp only [fold]
    split
    · split <;> simp_all [HaleTrace.Term.eval]
    · rw [chosen_eval]; simp only [HaleTrace.Term.eval]
  | _ => rfl

/-- How a test of two known words comes out. -/
def known (c : HaleTrace.Test) : Option Bool :=
  match fold c.a, fold c.b with
  | .lit x, .lit y => some (c.rel.test c.bytes (BitVec.ofNat 64 x) (BitVec.ofNat 64 y))
  | _, _ => none

/-- A term with the word one load returned replaced by zero. -/
def zeroed (site : Nat) : Sym → Sym
  | .read s => if s == site then .lit 0 else .read s
  | .plus b d => .plus (zeroed site b) d
  | .add a b => .add (zeroed site a) (zeroed site b)
  | .sub a b => .sub (zeroed site a) (zeroed site b)
  | .mul a b => .mul (zeroed site a) (zeroed site b)
  | .band a b => .band (zeroed site a) (zeroed site b)
  | .bor a b => .bor (zeroed site a) (zeroed site b)
  | .bxor a b => .bxor (zeroed site a) (zeroed site b)
  | .shl a n => .shl (zeroed site a) n
  | .shr a n => .shr (zeroed site a) n
  | .pick bytes rel a b t f =>
    .pick bytes rel (zeroed site a) (zeroed site b) (zeroed site t) (zeroed site f)
  | t => t

/-! ### One target's code -/

/-! ### Floating-point registers -/

/-- A floating-point value while code is read: the operations that made
    it, in their order. `entry` is a register as the reading found it,
    `bits` the binary64 value whose bits a word holds, `ofWord` a
    signed word converted, and `saved` the number the caller left in a
    register. `pick` is `hit` where `left` is below
    `right`, or equal to it when `closed`, and `miss` elsewhere. -/
inductive Fv where
  | lit (v : Rat)
  | ofWord (t : Sym)
  | bits (t : Sym)
  | entry (r : Nat)
  | add (a b : Fv)
  | sub (a b : Fv)
  | mul (a b : Fv)
  | div (a b : Fv)
  | pick (closed : Bool) (left right hit miss : Fv)
  -- The caller's number in a register: it can be saved and restored,
  -- and has no value here.
  | saved (r : Nat)
  -- The number in a slot of the frame, at an offset from the stack
  -- pointer, when the reading began.
  | slot (o : Int)
  deriving DecidableEq, Repr

/-- One 64-bit lane of a vector register: a binary64 number, a word, or
    the outcome of a comparison of two numbers (all ones where `left` is
    below `right`, or equal to it when `closed`, and zero elsewhere). -/
inductive Lane where
  | num (v : Fv)
  | word (t : Sym)
  | mask (closed : Bool) (left right : Fv)
  deriving DecidableEq, Repr

/-- A lane as a number: a word is the binary64 value of its bits. -/
def Lane.number : Lane → Option Fv
  | .num v => some v
  | .word t => some (.bits t)
  | .mask .. => none

/-- A lane as a word: a number that is a word's bits is that word. A
    number has no bits of its own here: a zero may be either sign. -/
def Lane.asWord : Lane → Option Sym
  | .word t => some t
  | .num (.bits t) => some t
  | _ => none

/-- The floating-point side of a reading: the registers written so far,
    the registers a call has left with no number, the two numbers last
    compared, the registers that hold the outcome of a comparison (where
    equality counts, the lower and the higher number), the numbers
    stored in the frame by offset, and the words that are a number with
    its fraction dropped, under the name the integer side has for each.
    Where `open_` holds, a register not written is an input of the
    reading under its own number. Elsewhere it has no number. -/
structure Floats where
  regs : List (Nat × Fv) := []
  lost : List Nat := []
  open_ : Bool := true
  compared : Option (Fv × Fv) := none
  masks : List (Nat × Bool × Fv × Fv) := []
  frame : List (Int × Fv) := []
  dropped : List (Nat × Fv) := []
  -- Vector registers whose two 64-bit lanes are known as lanes.
  lanes : List (Nat × Lane × Lane) := []
  -- Whether a load from a frame slot this reading has not written is
  -- the slot's number when the reading began, in a reading that is not
  -- open: one instruction run on the machine.
  slots : Bool := false
  -- Every slot of the frame, by offset and width, that the reading has
  -- written or the integer side has held: what a cell may have changed
  -- above its stack pointer, kept even where a later store or a raise
  -- of the stack pointer takes a slot out of `frame`.
  wrote : List (Int × Nat) := []
  -- Registers whose low lane is known and whose upper lane is not: one a
  -- call kept (ARM64 keeps the low half of V8-V15 only), or one the code
  -- between cells left as its low lane.
  halves : List Nat := []
  deriving DecidableEq, Repr

/-- A register's number. One that holds a comparison's outcome, one a
    call has made unknown, and, where the reading is closed, one it has
    not written have none. -/
def Floats.read (f : Floats) (r : Nat) : Option Fv :=
  if f.masks.any (·.1 == r) then none else
  match f.regs.lookup r with
  | some v => some v
  | none =>
    match f.lanes.lookup r with
    | some (low, _) => low.number
    | none => if f.open_ && !f.lost.contains r then some (.entry r) else none

/-- A vector register's two lanes. A register written as a scalar has
    an upper lane of zero bits, as ARM64's scalar forms leave it. One
    the reading has not written has none, and neither has one whose
    upper lane is not known. -/
def Floats.vread (f : Floats) (r : Nat) : Option (Lane × Lane) :=
  match f.lanes.lookup r with
  | some l => some l
  | none =>
    if f.halves.contains r then none
    else (f.regs.lookup r).map fun v => (.num v, .word (.lit 0))

/-- Write both lanes of a vector register. -/
def Floats.vset (f : Floats) (r : Nat) (l : Lane × Lane) : Floats :=
  {f with lanes := (r, l) :: f.lanes.filter (·.1 != r), regs := f.regs.filter (·.1 != r),
          masks := f.masks.filter (·.1 != r), lost := f.lost.filter (· != r),
          halves := f.halves.filter (· != r)}

/-- Write a number to a register, the upper lane zero as an ARM64
    scalar write leaves it. (An x86-64 scalar form keeps its first
    source's upper lane, but nothing here reads an x86-64 register as
    two lanes.) -/
def Floats.set (f : Floats) (r : Nat) (v : Fv) : Floats :=
  {f with regs := (r, v) :: f.regs.filter (·.1 != r), masks := f.masks.filter (·.1 != r),
          lost := f.lost.filter (· != r), lanes := f.lanes.filter (·.1 != r),
          halves := f.halves.filter (· != r)}

/-- After a call: the registers a call keeps are as they were, the
    others have no number, and nothing compared survives. The numbers in
    the frame and the names of dropped words stay. -/
def Floats.called (f : Floats) (keep : List Nat) (count : Nat) : Floats :=
  -- A kept vector register keeps its low lane only, as a scalar.
  let low := f.lanes.filterMap fun (r, l, _) =>
    if keep.contains r then l.number.map fun v => (r, v) else none
  -- A kept register that had no number before the call has none after
  -- it: one already lost, one holding a comparison's outcome, and one
  -- whose low lane is no number. In an open reading it would otherwise
  -- read as the number it was entered with.
  let still := keep.filter fun r =>
    f.lost.contains r || f.masks.any (·.1 == r) ||
      f.lanes.any fun (q, l, _) => q == r && l.number.isNone
  -- A kept register's upper lane is not kept.
  {f with regs := low ++ f.regs.filter (fun e => keep.contains e.1),
          lost := (List.range count).filter (fun r => !keep.contains r) ++ still,
          compared := none, masks := [], lanes := [], halves := keep}

/-- One floating-point instruction: the place after it, or a branch on
    two numbers, to `taken` where `left` is below `right` (or equal to
    it when `closed`) and to `fall` elsewhere. -/
inductive FStep where
  | go (next : Nat) (s : State) (f : Floats)
  | fork (closed : Bool) (left right : Fv) (taken fall : Nat) (s : State) (f : Floats)

/-- What the reading of a cell needs of a target. Places are offsets in
    the code of `main`. -/
structure Arch where
  registers : Nat
  -- The registers a call leaves as they were.
  keep : List Nat
  step : Nat → State → Option HaleTrace.Next
  -- A direct call at a place: its target, and the place after it.
  call : Nat → Option (Int × Nat)
  -- The register of the first argument.
  first : Nat
  -- The word a print call is given, and what else the call needs.
  printed : State → Option Sym
  ready : State → Bool
  -- One floating-point instruction at a place. A target that does not
  -- say refuses every one: a reading then stops at such an instruction
  -- instead of stepping over it.
  float : Nat → State → Floats → Option FStep := fun _ _ _ => none
  -- The floating-point registers a call keeps, and how many there are.
  floatKeep : List Nat := []
  floatCount : Nat := 32

/-- A draw's answer is an input of its own, numbered past the registers. -/
def drawAt (k : Nat) : Nat := 1000 + k

/-- The bytes of `main`, from the image. -/
def bytesOf (im : Image) : List Nat :=
  (List.range im.size).map fun i => (im.fetch (im.start + i) 1).getD 0

/-- One instruction of `main` at a place, read by a target's trace
    reader `step`, which takes a base address, the code there and a
    place in it. It is given the instruction's own bytes, with the
    place as the base: that reads every instruction whose result does
    not depend on the rest of `main`, at the cost of its own bytes. A
    branch, whose target has to lie in `main`, is read with `main`
    whole. Both ways compute an address from the same sum of base and
    place. -/
def stepAt (im : Image) (width : Nat)
    (step : Nat → List Nat → Nat → State → Option HaleTrace.Next)
    (more : Nat → State → Option HaleTrace.Next := fun _ _ => none)
    (pc : Nat) (s : State) : Option HaleTrace.Next :=
  let near : Option HaleTrace.Next := do
    let bytes ← (List.range width).mapM fun i => im.fetch (im.start + pc + i) 1
    match step (im.start + pc) bytes 0 s with
    | some (.go next s') => some (.go (pc + next) s')
    | some (.emit e next s') => some (.emit e (pc + next) s')
    | _ => none
  -- `more` is a target's forms the shared reader does not have. They
  -- read one instruction each, so they are tried before the retry with
  -- the whole of `main`.
  (near.orElse fun _ => more pc s).orElse fun _ => step im.start (bytesOf im) pc s

/-- The registers as a fixed list, one entry each, once 24 writes have been
    put in front of it. Until then the state is as it was: `get` takes the
    newest entry. The 24 only weighs two costs of a proof by evaluation,
    making the list and looking through a longer one, and any number gives
    the same words. A word is evaluated where it is used. -/
def tidy (a : Arch) (s : State) : State :=
  match s.regs.drop (a.registers+24) with
  | [] => s
  | _ => {s with regs := (List.range a.registers).map fun r => (r, s.get r)}

/-- The state holds words only: no instruction has put anything in a
    vector register. A cell and the code between cells are read as
    scalar integer code, and anything else is refused. -/
def scalar (s : State) : Bool := s.lanes.isEmpty && s.tops.isEmpty

/-- The state after a load of a guard word: the load is no event and
    the word is zero. -/
def quiet (before after : State) : State :=
  let z := zeroed before.site
  {after with regs := after.regs.map fun (r, t) => (r, z t),
              flags := after.flags.map fun c => {c with a := z c.a, b := z c.b},
              carry := after.carry.map fun c => {c with a := z c.a, b := z c.b},
              site := before.site, widths := before.widths}

/-- One word where a test holds and another where it does not. Two sums
    with a common part are that part and the choice of the rest. -/
def joined (c : HaleTrace.Test) (x y : Sym) : Sym :=
  if x == y then x else
  match x, y with
  | .add u p, .add v q =>
    if p == q then .add (.pick c.bytes c.rel c.a c.b u v) p
    else if u == v then .add u (.pick c.bytes c.rel c.a c.b p q)
    else .pick c.bytes c.rel c.a c.b x y
  | _, _ => .pick c.bytes c.rel c.a c.b x y

/-- A joined word has the value of the side the test picks. -/
theorem joined_eval (sp : Nat) (w : Nat → Nat) (e : HaleTrace.Env) (c : HaleTrace.Test)
    (x y : Sym) :
    (joined c x y).eval sp w e = if c.holds sp w e then x.eval sp w e else y.eval sp w e := by
  unfold joined
  split
  · rename_i h
    have same : x = y := by simpa using h
    subst same; simp
  · split
    · split
      · rename_i h
        have same := eq_of_beq h
        subst same
        simp only [HaleTrace.Term.eval, HaleTrace.Test.holds]
        by_cases t : c.rel.test c.bytes (c.a.eval sp w e) (c.b.eval sp w e) = true <;> simp [t]
      · split
        · rename_i h
          have same := eq_of_beq h
          subst same
          simp only [HaleTrace.Term.eval, HaleTrace.Test.holds]
          by_cases t : c.rel.test c.bytes (c.a.eval sp w e) (c.b.eval sp w e) = true <;> simp [t]
        · by_cases t : c.rel.test c.bytes (c.a.eval sp w e) (c.b.eval sp w e) = true <;>
            simp [t, HaleTrace.Term.eval, HaleTrace.Test.holds]
    · by_cases t : c.rel.test c.bytes (c.a.eval sp w e) (c.b.eval sp w e) = true <;>
        simp [t, HaleTrace.Term.eval, HaleTrace.Test.holds]

/-- The two sides of a branch, at the place where they meet. Both have
    to have the stack pointer in the same place and the same slots of
    the frame written, and a slot holds the choice of its two words. -/
def join (a : Arch) (c : HaleTrace.Test) (x y : State) : Option State := do
  guard (x.sp == y.sp && x.saved == y.saved && x.exposed == y.exposed)
  guard (x.frame.map (fun e => (e.1, e.2.1)) == y.frame.map (fun e => (e.1, e.2.1)))
  return {x with
    frame := (x.frame.zip y.frame).map fun (p, q) => (p.1, p.2.1, joined c p.2.2 q.2.2),
    regs := (List.range a.registers).map fun r => (r, joined c (x.get r) (y.get r)),
    flags := if x.flags == y.flags then x.flags else none,
    carry := if x.carry == y.carry then x.carry else none,
    lanes := []}

/-- One number where a comparison holds and another where it does not.
    Two results of the same operation with a common operand are that
    operation on the common operand and the choice of the others: the
    rounded result of the chosen operand is the chosen rounded result. -/
def fjoined (closed : Bool) (l r : Fv) : Fv → Fv → Fv
  | .add x a, .add y b =>
    if x == y then .add x (fjoined closed l r a b)
    else if a == b then .add (fjoined closed l r x y) a
    else .pick closed l r (.add x a) (.add y b)
  | .mul x a, .mul y b =>
    if x == y then .mul x (fjoined closed l r a b)
    else if a == b then .mul (fjoined closed l r x y) a
    else .pick closed l r (.mul x a) (.mul y b)
  | u, v => if u == v then u else .pick closed l r u v

/-- The two sides of a branch on two numbers, at the place where they
    meet. `x` is the side the branch takes. Their integer sides have to
    be the same. A floating-point register or frame slot whose number
    differs between them is the choice of its two numbers. -/
def joinFloat (a : Arch) (closed : Bool) (l r : Fv) (x : State) (fx : Floats) (y : State)
    (fy : Floats) : Option (State × Floats) := do
  guard (x.sp == y.sp && x.saved == y.saved && x.exposed == y.exposed)
  -- A word that differs between the two sides is not known after them:
  -- it gets a name of its own, so a reading that uses it later fails
  -- instead of taking either side. The names are past those of draws
  -- (64k+r), of quiet calls and of dropped words (2^40+i), and they are
  -- numbered by the reading's own count, which each join moves on, so a
  -- join the reading comes to again names its words anew. A slot of the
  -- frame that differs is gone, so a later load of it is refused.
  let same := fun (e : Int × Nat × Sym) =>
    y.frame.any fun e' => e'.1 == e.1 && e'.2.1 == e.2.1 && fold e'.2.2 == fold e.2.2
  let n := max x.site y.site
  let x := {x with frame := x.frame.filter same, site := n + 1}
  let x : State := (List.range a.registers).foldl (fun s i =>
    if fold (s.get i) == fold (y.get i) then s else s.put i (.fresh (2^41 + 64*n + i))) x
  guard (fx.open_ == fy.open_ && fx.dropped == fy.dropped && fx.lanes == fy.lanes)
  -- A register that holds a number on both sides holds their join. One
  -- that has none on a side, a comparison's outcome there, has none
  -- after, unless both sides hold the same outcome.
  let masks := if fx.masks == fy.masks then fx.masks else []
  let names := (fx.regs.map (·.1) ++ fy.regs.map (·.1) ++ fx.masks.map (·.1) ++
    fy.masks.map (·.1)).eraseDups
  let regs := names.filterMap fun i => do
    let u ← fx.read i
    let v ← fy.read i
    pure (i, fjoined closed l r u v)
  let gone := names.filter fun i => !regs.any (·.1 == i) && !masks.any (·.1 == i)
  let slots := (fx.frame.map (·.1) ++ fy.frame.map (·.1)).eraseDups
  let frame ← slots.mapM fun o => do
    let u ← fx.frame.lookup o
    let v ← fy.frame.lookup o
    pure (o, fjoined closed l r u v)
  return ({x with flags := none, carry := none, lanes := []},
    {fx with regs, frame, masks,
             wrote := fy.wrote.foldl (fun w e => if w.contains e then w else e :: w) fx.wrote,
             -- A register that is a scalar on one side only has, on the
             -- other, an upper lane nothing here knows.
             halves := (fx.halves ++ fy.halves ++ (regs.filter fun (i, _) =>
               !(fx.regs.any (·.1 == i) && fy.regs.any (·.1 == i))).map (·.1)).eraseDups,
             lost := (fx.lost ++ fy.lost ++ gone).eraseDups,
             compared := if fx.compared == fy.compared then fx.compared else none})

/-- The floating-point side after the two sides of a test on words:
    what both have. A register or slot that holds one number on both
    sides keeps it; one that differs, or that a side has lost, as after a
    quiet call on one side only, has none after. -/
def Floats.meet (x y : Floats) : Option Floats := do
  guard (x.open_ == y.open_ && x.dropped == y.dropped && x.slots == y.slots)
  -- The slots either side wrote, which only grow.
  let wrote := y.wrote.foldl (fun w e => if w.contains e then w else e :: w) x.wrote
  if x == y then return x
  -- Comparison outcomes and vector lanes stay only where both sides have
  -- the same.
  let masks := if x.masks == y.masks then x.masks else []
  let lanes := if x.lanes == y.lanes then x.lanes else []
  let names := (x.regs.map (·.1) ++ y.regs.map (·.1) ++ x.masks.map (·.1) ++ y.masks.map (·.1) ++
    x.lanes.map (·.1) ++ y.lanes.map (·.1) ++ x.lost ++ y.lost).eraseDups
  -- A register with lanes on either side, where the lanes are not kept,
  -- has no number after: read as a scalar, its upper lane would be zero.
  let laned := if x.lanes == y.lanes then [] else x.lanes.map (·.1) ++ y.lanes.map (·.1)
  let special := fun r => masks.any (·.1 == r) || lanes.any (·.1 == r)
  let regs := names.filterMap fun r =>
    if special r || laned.contains r then none else do
      let u ← x.read r
      let v ← y.read r
      if u == v then some (r, u) else none
  -- Every other register named on either side has no number: in an open
  -- reading it would otherwise read as the number it was entered with.
  let lost := names.filter fun r => !special r && !regs.any (·.1 == r)
  let frame := x.frame.filter fun e => y.frame.contains e
  let compared := if x.compared == y.compared then x.compared else none
  -- A register whose upper lane is not known on either side is not known
  -- after them.
  -- A register kept here has a zero upper lane only where both sides
  -- hold it as a scalar: one either side has only as the number it was
  -- entered with has an upper lane not known.
  let halves := (x.halves ++ y.halves ++ regs.filterMap fun (r, _) =>
    if (x.regs.lookup r).isSome && (y.regs.lookup r).isSome then none else some r).eraseDups
  return {x with regs := regs, frame := frame, lost := lost, masks := masks,
                 compared := compared, lanes := lanes, wrote := wrote, halves := halves}

/-- How a comparison of two literal numbers comes out. -/
def decided (closed : Bool) : Fv → Fv → Option Bool
  | .lit x, .lit y => some (if closed then decide (x ≤ y) else decide (x < y))
  | _, _ => none

/-- The stack pointer a cell is read with, as an offset below the top
    of the frame it works in. A cell stores above it and has it back
    in place at the print. -/
def depth : Int := -4096

/-- Whether eight bytes at `o` stay clear of the slots of a frame or
    sit exactly on one of eight bytes. -/
def clear (o : Int) (frame : List (Int × Nat × Sym)) (exact : Bool) : Bool :=
  frame.all fun e => (exact && e.1 == o && e.2.1 == 8) || o + 8 ≤ e.1 || e.1 + e.2.1 ≤ o

/-- A floating-point store of eight bytes to the frame slot at `o`, an
    offset from the top of the frame. It has to be in the frame, clear
    of the registers the function pushed, and clear of every other slot
    or exactly on one. The integer side's word there is gone from then
    on. -/
def Floats.store (f : Floats) (s : State) (o : Int) (v : Fv) : Option (State × Floats) := do
  guard (o ≥ s.sp && o + 8 ≤ 0)
  guard (s.saved.all fun e => o + 8 ≤ e.1 || e.1 + 8 ≤ o)
  guard (clear o s.frame true)
  guard (f.frame.all fun e => e.1 == o || o + 8 ≤ e.1 || e.1 + 8 ≤ o)
  pure ({s with frame := s.frame.filter (·.1 != o)},
    {f with frame := (o, v) :: f.frame.filter (·.1 != o), wrote := (o, 8) :: f.wrote})

/-- A floating-point load of eight bytes from the frame slot at `o`: the
    number this reading stored there, the bits of the word the integer
    side stored there, or the slot's number when the reading began,
    named by its offset above the stack pointer the cell is read with. -/
def Floats.load (f : Floats) (s : State) (o : Int) : Option Fv := do
  guard (o ≥ s.sp && o + 8 ≤ 0)
  guard (s.saved.all fun e => o + 8 ≤ e.1 || e.1 + 8 ≤ o)
  match f.frame.lookup o with
  | some v => some v
  | none =>
    match s.frame.find? (·.1 == o) with
    | some (_, 8, t) => some (.bits t)
    | some _ => none
    | none =>
      guard (clear o s.frame false && (f.open_ || f.slots))
      guard (f.frame.all fun e => o + 8 ≤ e.1 || e.1 + 8 ≤ o)
      -- The number a slot held when the reading began is only that of a
      -- slot at or above where it began, which the reading has not
      -- written since: a slot it wrote and then lost, at a raise of the
      -- stack pointer or a join, holds no number known here.
      guard (o ≥ depth && f.wrote.all fun e => o + 8 ≤ e.1 || e.1 + e.2 ≤ o)
      pure (.slot (o - depth))

/-- The floating-point side after an integer instruction.
    - The instruction may have written the flags, which the integer and
      floating-point sides share, so no comparison of numbers is known
      from then on.
    - A slot the integer side wrote is its own from then on. A
      floating-point store leaves no slot of the integer side on its
      bytes, so a slot of the integer side that meets a floating-point
      one is newer.
    - A slot below the stack pointer is gone: anything may write there.
    - Every slot the integer side holds is counted as written, so what a
      cell changed is still known after a later store or a raise of the
      stack pointer takes the slot away. The registers it saved to the
      stack (a push, a pair store) are such slots, eight bytes each.
    - With the stack pointer above where the cell began, the bytes in
      between are below it, where anything may write: they are counted
      as written too. -/
def Floats.written (f : Floats) (s' : State) : Floats :=
  let exposed := if s'.sp > depth then [(depth, (s'.sp - depth).toNat)] else []
  let held := (s'.frame.map fun e => (e.1, e.2.1)) ++ (s'.saved.map fun e => (e.1, 8)) ++ exposed
  let wrote := held.foldl (fun w e => if w.contains e then w else e :: w) f.wrote
  {f with compared := none, wrote,
          frame := f.frame.filter fun (o, _) =>
            o ≥ s'.sp && held.all fun e => o + 8 ≤ e.1 || e.1 + e.2 ≤ o}

/-- The first side, with the slots either side wrote. -/
def Floats.union (x y : Floats) : Floats :=
  {x with wrote := y.wrote.foldl (fun w e => if w.contains e then w else e :: w) x.wrote}

/-- The end of the highest slot in a state's frame, in bytes above the
    cell's stack pointer. -/
def extent (s : State) : Nat :=
  s.frame.foldl (fun n (o, bytes, _) => max n (o - depth + bytes).toNat) 0

/-- The end of the highest slot written, integer or floating-point, in
    bytes above the cell's stack pointer. A floating-point slot is the
    eight bytes of a binary64 value. -/
def extentF (s : State) (f : Floats) : Nat :=
  max (extent s) (f.frame.foldl (fun n (o, _) => max n (o - depth + 8).toNat) 0)

/-- Read from a place to the next call, or to the first place at or
    past `stop` where that comes first. A branch on known words goes
    one way. Any other is followed on both sides to the place where
    they meet, and the reading goes on from there with each word the
    choice of its two: the side that starts lower is read to the first
    place at or past the start of the other, and the other to that
    place. Where that does not bring the two together, each is read to
    the next call, which has to be the same one. A load of a guard
    word is zero. Any other event, and an instruction the reader does
    not follow, is refused. The last number is how far above the cell's
    stack pointer the code has written so far: the highest end of a
    slot in any state on the way, on either side of a branch. A later
    store can replace a slot by a narrower one, and the bytes the wider
    one wrote are written all the same. -/
def reach (a : Arch) (guards : List (Nat × Nat)) (stop : Option Nat) :
    Nat → Nat → State → Floats → Nat → Option (Nat × State × Floats × Nat)
  | 0, _, _, _, _ => none
  | fuel+1, pc, s, f, top =>
    if (a.call pc).isSome || stop.any (pc ≥ ·) then some (pc, s, f, top) else
    -- A floating-point instruction is tried first: the integer reader
    -- would take some of its moves for vector registers.
    match a.float pc s f with
    | some (.go next s' f') => reach a guards stop fuel next (tidy a s') f' (max top (extentF s' f'))
    | some (.fork closed l r taken fall s' f') =>
      let top := max top (extentF s' f')
      let s' := tidy a s'
      match decided closed l r with
      | some true => reach a guards stop fuel taken s' f' top
      | some false => reach a guards stop fuel fall s' f' top
      | none =>
        let met : Option (Nat × State × Floats × Nat) := do
          guard (pc < taken && pc < fall)
          let (p, x, fx, u) ← reach a guards (some (max taken fall)) fuel (min taken fall) s' f' top
          guard (p ≥ max taken fall)
          let (q, y, fy, v) ← reach a guards (some p) fuel (max taken fall) s' f' top
          guard (p == q)
          -- `x` is the side that started lower.
          let (s, f) ← if taken ≤ fall then joinFloat a closed l r x fx y fy
            else joinFloat a closed l r y fy x fx
          return (p, s, f, max u v)
        match met with
        | some (p, s, f, top) => reach a guards stop fuel p s f top
        | none =>
          match reach a guards stop fuel taken s' f' top, reach a guards stop fuel fall s' f' top with
          | some (p, x, fx, u), some (q, y, fy, v) =>
            if p == q then (joinFloat a closed l r x fx y fy).map fun (s, f) => (p, s, f, max u v)
            else none
          | _, _ => none
    | none =>
    match (a.step pc s).filter fun
      | .go _ s' | .emit _ _ s' | .fork _ _ _ s' => scalar s'
      | _ => true with
    | some (.go next s') =>
      let f := f.written s'
      reach a guards stop fuel next (tidy a s') f (max top (extentF s' f))
    | some (.emit (.load (.image addr) n) next s') =>
      let f := f.written s'
      if addr ≥ 0 && guards.contains (addr.toNat, n) then
        reach a guards stop fuel next (tidy a (quiet s s')) f (max top (extentF s' f))
      else none
    | some (.fork c yes no s') =>
      let f := f.written s'
      let top := max top (extentF s' f)
      let s' := tidy a s'
      match known c with
      | some true => reach a guards stop fuel yes s' f top
      | some false => reach a guards stop fuel no s' f top
      | none =>
        -- After the two sides of a branch on words the floating-point
        -- side is what both have.
        let met : Option (Nat × State × Floats × Nat) := do
          guard (pc < yes && pc < no)
          let (p, x, fx, u) ← reach a guards (some (max yes no)) fuel (min yes no) s' f top
          guard (p ≥ max yes no)
          let (q, y, fy, v) ← reach a guards (some p) fuel (max yes no) s' f top
          guard (p == q)
          let fm ← Floats.meet fx fy
          -- `x` is the side that started lower.
          let s ← if yes ≤ no then join a c x y else join a c y x
          return (p, s, fm, max u v)
        match met with
        | some (p, s, f, top) => reach a guards stop fuel p s f top
        | none =>
          match reach a guards stop fuel yes s' f top, reach a guards stop fuel no s' f top with
          | some (p, x, fx, u), some (q, y, fy, v) =>
            if p == q then do
              let fm ← Floats.meet fx fy
              (join a c x y).map fun s => (p, s, fm, max u v)
            else none
          | _, _ => none
    | _ => none

/-! ### A cell -/

/-- The inputs below `n` that an expression reads. -/
def uses (n : Nat) : Expr → List Nat
  | .lit _ | .host => []
  | .input i => if i < n then [i] else []
  | .clip x | .shl x _ | .shr x _ => uses n x
  | .add x y | .mul x y | .sub x y | .band x y | .bor x y | .bxor x y => uses n x ++ uses n y
  | .pick _ x y a b => uses n x ++ uses n y ++ uses n a ++ uses n b

/-- The inputs from `n` on, counted from there. -/
def others (n : Nat) : Expr → List Nat
  | .lit _ | .host => []
  | .input i => if i < n then [] else [i - n]
  | .clip x | .shl x _ | .shr x _ => others n x
  | .add x y | .mul x y | .sub x y | .band x y | .bor x y | .bxor x y => others n x ++ others n y
  | .pick _ x y a b => others n x ++ others n y ++ others n a ++ others n b

/-- A wrapping sum as its summands, each of which reads exactly one
    draw. A summand that mixes two draws otherwise than by adding, or
    reads none, is refused. -/
def split (n : Nat) : Expr → Option (List Term)
  | .add x y =>
    match (uses n (.add x y)).eraseDups with
    | [i] => some [⟨i, .add x y⟩]
    | _ => do return (← split n x) ++ (← split n y)
  | e =>
    match (uses n e).eraseDups with
    | [i] => some [⟨i, e⟩]
    | _ => none

structure Cell where
  terms : List Term
  -- The registers the summands read.
  reads : List Nat
  -- The registers the cell leaves as it found them.
  kept : List Nat
  -- How many bytes from the stack pointer up the cell wrote, at any
  -- point of its reading.
  span : Nat
  -- The address of the format its line is printed with.
  format : Nat
  -- The place after the call that prints the cell's line.
  leave : Nat
  -- The floating-point registers the cell leaves as it found them.
  floats : List Nat := []
  -- The frame slots, by offset above its stack pointer, whose numbers
  -- the cell reads.
  slotReads : List Int := []
  -- The slots it writes, by offset and width, where that is all it
  -- writes above its stack pointer. Where this is none, everything up to
  -- `span` is taken to be written.
  writes : Option (List (Int × Nat)) := none

/-- The floating-point side after a call: as `called`, and a frame whose
    address a call could have loses its numbers. A slot below the stack
    pointer is the callee's. -/
def Floats.calledWith (f : Floats) (s : State) (keep : List Nat) (count : Nat) : Floats :=
  let g := f.called keep count
  if s.exposed then {g with frame := []} else {g with frame := g.frame.filter (·.1 ≥ s.sp)}

/-- The draws of a cell, from a place to the call that prints. Each draw
    is a call of the draw routine with the bound as its argument. A
    call of an address in `quiet` is no event of the cell: after it the
    registers a call may change are words nothing is known of, the
    result among them, and the registers a call keeps and the frame are
    as they were. What such a routine does elsewhere is for whoever
    gives the list to account for. `ends` says which call ends the
    cell, once all its draws are made. -/
def drawn (a : Arch) (im : Image) (draw : Int) (bound count : Nat) (quiet : List Int)
    (ends : Int → Bool) (entry : Int) :
    Nat → Nat → Nat → State → Floats → Nat → Option (Nat × State × Floats × Nat)
  | 0, _, _, _, _, _ => none
  | fuel+1, k, pc, s, f, top =>
    match reach a im.guards none 4096 pc s f top with
    | none => none
    | some (p, s, f, top) =>
      match a.call p with
      | none => none
      | some (target, next) =>
        -- A call writes below the stack pointer it is given. Above the
        -- one the cell started with, that is the frame a cell is held
        -- to leave.
        if s.sp > entry then none else
        if target == draw then
          if k < count && fold (s.get a.first) == .lit bound then
            let regs := (List.range a.registers).map fun r =>
              (r, if r == 0 then HaleTrace.Term.arg (drawAt k)
                  else if a.keep.contains r then s.get r else .fresh (64*k + r))
            drawn a im draw bound count quiet ends entry fuel (k+1) next
              {s with regs, flags := none, carry := none, lanes := []}
              (f.calledWith s a.floatKeep a.floatCount) top
          else none
        else if k == count && ends target then some (p, s, f, top)
        else if quiet.contains target then
          -- The unknown words of this call are named past those of the
          -- draws, by how many such calls came before it.
          let regs := (List.range a.registers).map fun r =>
            (r, if a.keep.contains r then s.get r
                else .fresh (64 * (count + 1 + s.site) + r))
          drawn a im draw bound count quiet ends entry fuel k next
            {s with regs, flags := none, carry := none, lanes := [], site := s.site + 1}
            (f.calledWith s a.floatKeep a.floatCount) top
        else none

/-- The state a cell is read from: the stack pointer at `depth`, the
    pinned registers as their addresses, every other register as an
    input under its own number, and each slot of `slots` as an input
    under the number given with it. A slot is its offset in bytes above
    the stack pointer and its width: a word the frame holds when the
    cell is entered, which the cell may load. -/
def entered (a : Arch) (pins : List (Nat × Nat)) (slots : List (Nat × Nat × Nat)) : State :=
  tidy a {sp := depth, regs := pins.map fun (r, at_) => (r, .image at_),
          frame := slots.map fun (o, bytes, name) => (depth + o, bytes, .arg name)}

/-- The code of a cell, from its first instruction to the call that
    ends it: the place of that call, the state there, with the
    arguments of the call in their registers and the frame as it
    stands, and how far above the stack pointer the code has a slot at
    any point, the slots it was given included. This is the reading a
    cell that prints is built on, for a cell that ends another way.
    `floats` is the floating-point side the cell starts with: by
    default every register is an input under its own number. -/
def body (a : Arch) (im : Image) (draw : Int) (bound count : Nat) (pins : List (Nat × Nat))
    (enter : Nat) (quiet : List Int) (ends : Int → Bool) (slots : List (Nat × Nat × Nat))
    (floats : Floats := {}) : Option (Nat × State × Floats × Nat) :=
  let initial := entered a pins slots
  drawn a im draw bound count quiet ends initial.sp (count + 257) 0 enter initial floats
    (extent initial)

/-- Read the cell at `enter`, which ends in the print of its line.
    `pins` are the registers read as addresses of the image. -/
def cell (a : Arch) (im : Image) (draw : Int) (bound count : Nat) (pins : List (Nat × Nat))
    (enter : Nat) (quiet : List Int := []) : Option Cell := do
  let initial := entered a pins []
  let (p, s, f, span) ← body a im draw bound count pins enter quiet
    (fun target => target ≥ 0 && im.services.lookup target.toNat == some .print) []
  let (_, leave) ← a.call p
  let .image format := fold (s.get a.first) | none
  guard (format ≥ 0 && im.formats.contains format.toNat && a.ready s && s.sp == depth)
  let total ← a.printed s
  let order := (List.range count).map drawAt ++ List.range a.registers
  let e ← HaleTrace.Term.expr order (fold total)
  let terms ← split count e
  let kept := a.keep.filter fun r => fold (s.get r) == initial.get r
  -- A call keeps some floating-point registers. Of those, the ones the
  -- cell never wrote are as the cell found them.
  let floats := a.floatKeep.filter fun r => (f.called a.floatKeep a.floatCount).read r == some (.entry r)
  return ⟨terms, (others count e).eraseDups, kept, span, format.toNat, leave, floats, [], none⟩

/-! ### The command -/

/-- What running on numbers needs of a target. -/
structure Target where
  arch : Image → Arch
  -- The state `main` is entered in.
  initial : Image → CPU
  -- The stack pointer's register, and the registers a call keeps.
  stack : Nat
  keep : List Nat
  -- A direct call at the program counter: its target and its length.
  call : Image → CPU → Option (Nat × Nat)
  -- Whether the program counter is at the return of `main`.
  returns : Image → CPU → Bool
  -- One instruction, and the rest of `main` to its exit.
  step : Image → CPU → Option CPU
  finish : Image → CPU → Option HaleCommand.Result
  -- The first argument's register, and the word a print call is given.
  first : Nat
  word : Image → CPU → Option Nat
  -- A store or load of floating-point registers on numbers, where the
  -- target has one. The default has none.
  floatFrame : Image → CPU → Floats → Option (CPU × Floats) := fun _ _ _ => none
  -- The floating-point registers `main` has to leave as its caller
  -- gave them.
  floatSaved : List Nat := []

/-- The bytes of the format a line's number is printed with: a signed
    decimal and a newline. -/
def decimal : List Nat := [37, 108, 108, 100, 10, 0]

/-- Whether the image holds a text, byte for byte, at an address. -/
def holds (im : Image) (s : CPU) (at_ : Nat) (bytes : List Nat) : Bool :=
  bytes.zipIdx.all fun (b, i) => s.read im (HaleCommand.relocated at_ + i) 1 == some b

/-- A header line a call writes: a text the image holds, byte for
    byte, at the address the call is given, or a number printed by the
    format above. The call then returns with the registers a call may
    change unknown. -/
def line (t : Target) (im : Image) (s : CPU)
    (role : HaleCommand.Service) (length : Nat) (text : String) : Option CPU := do
  let sp ← s.get t.stack
  let p ← s.get t.first
  guard (p ≥ HaleCommand.relocated 0 && p < HaleCommand.resolver 0)
  let at_ := p - HaleCommand.relocated 0
  if role == .putLine then
    let bytes := text.toUTF8.data.toList.map UInt8.toNat
    guard (!bytes.contains 0 && !bytes.contains 10)
    guard (holds im s at_ (bytes ++ [0]))
  else
    guard (role == .print && im.formats.contains at_ && holds im s at_ decimal)
    let v ← t.word im s
    guard (v < HaleCommand.queue && toString (BitVec.ofNat 64 v).toInt == text)
  return ({s with pc := s.pc + length,
                  world := s.world.forget (HaleCommand.stack - 65536) sp} : CPU).clobber t.keep none

/-- The registers' words, for the terms of a `Way`. -/
def env (s : CPU) : HaleTrace.Env :=
  { reg := fun r => BitVec.ofNat 64 ((s.get r).getD 0)
    oracle := fun _ => 0
    fresh := fun _ => 0 }

/-- Whether a term is a word for these registers: every register it
    reads holds a word and not an address, and it reads nothing else. -/
def wordy (s : CPU) : Sym → Bool
  | .arg r => (s.get r).any (· < HaleCommand.queue)
  | .lit _ => true
  | .plus b _ => wordy s b
  | .add a b => wordy s a && wordy s b
  | .sub a b => wordy s a && wordy s b
  | .mul a b => wordy s a && wordy s b
  | .band a b => wordy s a && wordy s b
  | .bor a b => wordy s a && wordy s b
  | .bxor a b => wordy s a && wordy s b
  | .shl a _ => wordy s a
  | .shr a _ => wordy s a
  | .pick _ _ a b t f => wordy s a && wordy s b && wordy s t && wordy s f
  | _ => false

/-- A number on the machine: the integer registers as the words they
    hold, and the floating-point ones as the numbers `fl` gives. Each
    operation is its exact result rounded to the nearest binary64 value,
    subnormal ones included, and an overflow has no number. A word
    converted has to be a word and not an address, and a register `fl`
    has no number for has no number here. -/
def Fv.number (stack : Nat) (s : CPU) (fl : Floats) : Fv → Option Rat
  | .lit v => some v
  | .entry r => match fl.read r with
    | some (.lit v) => some v
    | some (.bits (.lit w)) => HaleRound.ofBits w
    | _ => none
  | .ofWord t => if wordy s t then some (HaleRound.ofInt (t.eval stack (fun _ => 8) (env s)).toInt)
      else none
  | .bits t => if wordy s t then HaleRound.ofBits (t.eval stack (fun _ => 8) (env s)).toNat else none
  | .add x y => do HaleRound.addF (← x.number stack s fl) (← y.number stack s fl)
  | .sub x y => do HaleRound.subF (← x.number stack s fl) (← y.number stack s fl)
  | .mul x y => do HaleRound.mulF (← x.number stack s fl) (← y.number stack s fl)
  | .div x y => do HaleRound.divF (← x.number stack s fl) (← y.number stack s fl)
  | .pick closed l r hit miss => do
    let x ← l.number stack s fl
    let y ← r.number stack s fl
    if (if closed then decide (x ≤ y) else decide (x < y)) then hit.number stack s fl
    else miss.number stack s fl
  | .saved _ => none
  | .slot o => do
    let sp ← s.get stack
    HaleRound.ofBits (← HaleCommand.load (HaleCommand.offset sp o) 8 s.world.memory)

/-- Whether the machine's number has its sign bit set, where that is
    known. A number below zero has, one above has not. A zero has the
    sign IEEE 754 gives it under rounding to the nearest: a conversion
    from a word makes a positive one; a sum is zero only where its
    operands cancel exactly, and is negative only where both are
    negative zeros (a difference, where the first is a negative zero
    and the second a positive one); a product or a quotient has the
    exclusive or of its operands' signs. A literal zero has none known:
    it is a number some step left without its sign. -/
def Fv.negative (stack : Nat) (s : CPU) (fl : Floats) : Fv → Option Bool
  | .lit v => if v < 0 then some true else if v > 0 then some false else none
  | .bits t => if wordy s t then some ((t.eval stack (fun _ => 8) (env s)).toNat % 2^64 ≥ 2^63) else none
  | .ofWord t => (Fv.ofWord t).number stack s fl |>.map (· < 0)
  | .slot o => do
    let sp ← s.get stack
    let w ← HaleCommand.load (HaleCommand.offset sp o) 8 s.world.memory
    let _ ← HaleRound.ofBits w
    pure (w % 2^64 ≥ 2^63)
  | .entry r => match fl.read r with
    | some (.bits (.lit w)) => if (HaleRound.ofBits w).isSome then some (w % 2^64 ≥ 2^63) else none
    | some (.lit v) => if v < 0 then some true else if v > 0 then some false else none
    | _ => none
  | .add a b => do
    let x ← (Fv.add a b).number stack s fl
    if x ≠ 0 then return decide (x < 0)
    if (← a.number stack s fl) ≠ 0 then return false
    pure ((← Fv.negative stack s fl a) && (← Fv.negative stack s fl b))
  | .sub a b => do
    let x ← (Fv.sub a b).number stack s fl
    if x ≠ 0 then return decide (x < 0)
    if (← a.number stack s fl) ≠ 0 then return false
    pure ((← Fv.negative stack s fl a) && !(← Fv.negative stack s fl b))
  | .mul a b => do
    let _ ← (Fv.mul a b).number stack s fl
    pure ((← Fv.negative stack s fl a) != (← Fv.negative stack s fl b))
  | .div a b => do
    let _ ← (Fv.div a b).number stack s fl
    pure ((← Fv.negative stack s fl a) != (← Fv.negative stack s fl b))
  | .pick closed l r hit miss => do
    let x ← l.number stack s fl
    let y ← r.number stack s fl
    if (if closed then decide (x ≤ y) else decide (x < y)) then Fv.negative stack s fl hit
    else Fv.negative stack s fl miss
  | .saved _ => none

/-- A number on the machine as a literal, or, for a zero whose sign is
    known by `negative`, as its bits. A zero whose sign is not known is
    a literal. -/
def Fv.settled (stack : Nat) (s : CPU) (fl : Floats) (v : Fv) : Option Fv := do
  let x ← v.number stack s fl
  if x ≠ 0 then return .lit x
  match v.negative stack s fl with
  | some false => return .bits (.lit 0)
  | some true => return .bits (.lit (2^63))
  | none => return .lit 0

/-- The number of a settled one. -/
def Fv.literal : Fv → Option Rat
  | .lit x => some x
  | .bits (.lit w) => HaleRound.ofBits w
  | _ => none

/-- A power of two, of any integer exponent. -/
def pow2 (e : Int) : Rat := if e ≥ 0 then ((2 ^ e.toNat : Nat) : Rat) else 1 / ((2 ^ (-e).toNat : Nat) : Rat)

/-- The bits of a binary64 value. A number that is not one has none, and
    so has zero, whose sign the numbers here do not keep. The bits are
    checked against the decoder. -/
def bitsOf (v : Rat) : Option Nat := do
  guard (v ≠ 0)
  let a := if v < 0 then -v else v
  let b ← do
    -- The exponent: `2^e ≤ a < 2^(e+1)`.
    let guess : Int := (Nat.log2 a.num.natAbs : Int) - (Nat.log2 a.den : Int)
    let e := if pow2 guess ≤ a then guess else guess - 1
    if e < -1022 then
      let m := a * pow2 1074
      guard (m.den == 1 && m.num < 2^52)
      pure m.num.toNat
    else
      guard (e ≤ 1023)
      let m := a * pow2 (52 - e)
      guard (m.den == 1 && m.num ≥ 2^52 && m.num < 2^53)
      pure ((e + 1023).toNat * 2^52 + (m.num.toNat - 2^52))
  let bits := (if v < 0 then 2^63 else 0) + b
  guard (HaleRound.ofBits bits == some v)
  pure bits

/-- The machine's memory with the numbers of `frame`, slots by offset
    above the stack pointer `sp`, stored as their bits: the bytes of a
    zero of either sign, or of a number that is no binary64 value, are
    unknown. -/
def storeNumbers (w : HaleCommand.World) (sp : Nat) (frame : List (Int × Fv)) : HaleCommand.World :=
  frame.foldr (fun (o, v) w =>
    let at_ := HaleCommand.offset sp o
    let bits := match v with
      | .bits (.lit b) => if b < 2^64 then some b else none
      | .lit x => bitsOf x
      | _ => none
    match bits with
    | some b => w.write at_ 8 b
    | none => w.forget at_ (at_ + 8)) w

/-- A word as the trace reader has it: a literal, or an address of the
    image. Any other number is none. -/
def wordOf (v : Nat) : Option Sym :=
  if v < HaleCommand.queue then some (.lit v)
  else if v ≥ HaleCommand.relocated 0 && v < HaleCommand.resolver 0 then
    some (.image (v - HaleCommand.relocated 0))
  else none

/-- Every number of a floating-point side evaluated on the machine, so
    that it holds only literals and the caller's numbers. -/
def Floats.settle (stack : Nat) (s : CPU) (before after : Floats) : Option Floats := do
  let num := fun (v : Fv) => match v with
    | .saved r => some (Fv.saved r)
    | v => v.settled stack s before
  let regs ← after.regs.mapM fun (r, v) => do pure (r, ← num v)
  let compared ← match after.compared with
    | some (x, y) => do pure (some (← num x, ← num y))
    | none => pure none
  let masks ← after.masks.mapM fun (r, c, x, y) => do pure (r, c, ← num x, ← num y)
  let frame ← after.frame.mapM fun (o, v) => do pure (o, ← num v)
  let lane := fun (l : Lane) => match l with
    | .num v => (num v).map Lane.num
    | .word t => if wordy s t then some (Lane.word (.lit (t.eval stack (fun _ => 8) (env s)).toNat))
        else none
    | .mask c x y => do pure (Lane.mask c (← num x) (← num y))
  let lanes ← after.lanes.mapM fun (r, a, b) => do pure (r, ← lane a, ← lane b)
  return {after with regs, compared, masks, frame, lanes, dropped := []}

/-- One floating-point instruction on numbers. The integer registers are
    the words the machine holds, the floating-point ones the literal
    numbers of `fl`. A conversion that drops a fraction writes its word
    to the machine. -/
def floatOn (stack : Nat) (a : Arch) (im : Image) (s : CPU) (fl : Floats) :
    Option (CPU × Floats) := do
  -- The frame is the machine's memory: a load from it is the number
  -- there, a store puts the number's bits there.
  let st : State :=
    {sp := depth,
     regs := (List.range a.registers).filterMap fun r =>
      ((s.get r).bind wordOf).map fun v => (r, v)}
  -- One instruction on the machine reads the memory as it is: what
  -- earlier ones wrote is in it.
  let fl := {fl with frame := [], slots := true, wrote := []}
  match ← a.float (s.pc - im.start) st fl with
  | .go next st' fl' =>
    -- Each word written from a number is that number, its fraction
    -- dropped. Out of a signed word's range the machines differ, and
    -- such a word is not read.
    let written ← fl'.dropped.mapM fun (name, v) => do
      let x ← v.number stack s fl
      guard (x.abs < 2^63)
      let r ← (List.range a.registers).find? fun r => st'.get r == .fresh name
      pure (r, ((HaleRound.toInt x) % (2^64 : Int)).toNat)
    let fl'' ← Floats.settle stack s fl fl'
    let sp ← s.get stack
    let stored := fl''.frame.map fun (o, v) => (o - depth, v)
    let world := storeNumbers s.world sp stored
    let s := written.foldl (fun c (r, v) => c.put r v) {s with pc := im.start + next, world}
    -- A comparison of numbers writes the flags the integer side reads:
    -- no comparison of words is known after it.
    let s := if fl''.compared.isSome then {s with order := none, equalityOnly := false} else s
    return (s, {fl'' with frame := [], slots := false, wrote := []})
  | .fork closed l r taken fall _ fl' =>
    let x ← l.number stack s fl
    let y ← r.number stack s fl
    let go := if closed then decide (x ≤ y) else decide (x < y)
    let fl'' ← Floats.settle stack s fl fl'
    guard fl''.frame.isEmpty
    return ({s with pc := im.start + (if go then taken else fall)},
      {fl'' with slots := false, wrote := []})

/-- One integer instruction on numbers that the command reader does not
    run, read by the trace reader with the machine's words as literals.
    It is taken only where it reads no memory, writes no memory and
    sets no flags, and every register it writes comes out as a known
    word. -/
def wordsOn (a : Arch) (im : Image) (s : CPU) : Option CPU := do
  let st : State :=
    {regs := (List.range a.registers).filterMap fun r =>
      ((s.get r).bind wordOf).map fun v => (r, v)}
  let .go next st' ← a.step (s.pc - im.start) st | none
  guard (st'.flags.isNone && st'.carry.isNone && st'.frame == st.frame && st'.sp == st.sp &&
    st'.lanes.isEmpty && st'.site == st.site)
  let written ← (List.range a.registers).filterMapM fun r => do
    let v := fold (st'.get r)
    if v == st.get r then pure none else
    match v with
    | .lit n => pure (some (r, n % 2^64))
    | .image at_ => do
      guard (at_ ≥ 0)
      pure (some (r, HaleCommand.relocated at_.toNat))
    | _ => none
  return written.foldl (fun c (r, v) => c.put r v) {s with pc := im.start + next}

/-- Run on numbers from the entry of `main` to the first cell, with the
    header lines taken as the calls write them. `fl` is the
    floating-point registers as numbers: a floating-point instruction is
    run on them where the command reader has no step for it, and a call
    leaves only those it keeps. -/
def start (t : Target) (im : Image) (enter : Nat) :
    Nat → CPU → Floats → List String → Option (CPU × Floats)
  | 0, _, _, _ => none
  | fuel+1, s, fl, lines =>
    let a := t.arch im
    let called := fl.called a.floatKeep a.floatCount
    if s.pc == enter then (if lines.isEmpty then some (s, fl) else none) else
    match t.call im s with
    | some (target, length) =>
      match im.services.lookup target with
      | some role =>
        if role == .putLine || role == .print then
          match lines with
          | text :: rest =>
            (line t im s role length text).bind fun s => start t im enter fuel s called rest
          | [] => none
        else (t.step im s).bind fun s => start t im enter fuel s called lines
      | none => (t.step im s).bind fun s => start t im enter fuel s called lines
    | none =>
      match floatOn t.stack a im s fl with
      | some (s, fl) => start t im enter fuel s fl lines
      | none => match t.floatFrame im s fl with
        | some (s, fl) => start t im enter fuel s fl lines
        | none =>
          -- An integer instruction may write the flags both sides share.
          match (t.step im s).orElse fun _ => wordsOn a im s with
          | some s => start t im enter fuel s {fl with compared := none} lines
          | none => none

/-- What the code after a cell does, as the tests it makes on the
    registers it is entered with and, at its end, the place it has come
    to and the registers it changed. -/
inductive Way where
  | stop (pc : Nat) (regs : List (Nat × Sym)) (floats : List (Nat × Option Fv)) (slots : List (Int × Fv))
  | test (c : HaleTrace.Test) (yes no : Way)
  | ftest (closed : Bool) (left right : Fv) (taken fall : Way)

/-- Read the code from a place as a `Way`, once, with the registers as
    inputs. It ends at the cell's first instruction, or in front of
    the first instruction that is a call, reads or writes memory other
    than a guard word, or is not followed here: there the runner on
    numbers takes over. No instruction it follows touches the stack. -/
def ways (a : Arch) (guards : List (Nat × Nat)) (enter : Nat) (initial : State) :
    Nat → Nat → State → Floats → Option Way
  | 0, _, _, _ => none
  | fuel+1, pc, s, f =>
    let here : Option Way :=
      if s.sp == initial.sp && s.frame == initial.frame && s.saved == initial.saved &&
          s.exposed == initial.exposed then
        -- A vector register goes on as its low lane, the number a scalar
        -- form reads; one whose low lane is no number has none.
        some (.stop pc ((List.range a.registers).filterMap fun r =>
          let v := fold (s.get r)
          if v == initial.get r then none else some (r, v))
          ((f.regs.filter fun (r, v) => v != .entry r).map (fun (r, v) => (r, some v)) ++
            f.lanes.map fun (r, l, _) => (r, l.number))
          (f.frame.map fun (o, v) => (o - depth, v)))
      else none
    if pc == enter || (a.call pc).isSome then here else
    -- An instruction that moves the stack pointer or writes a word to
    -- the frame is not followed here either: nothing this reading does
    -- to the stack could then be lost from view before the end. A
    -- floating-point number it writes to the frame is recorded, and run
    -- on numbers after each cell.
    let still := fun (s' : State) (_ : Floats) =>
      scalar s' && s'.sp == initial.sp && s'.frame == initial.frame &&
        s'.saved == initial.saved && s'.exposed == initial.exposed
    match (a.float pc s f).filter fun
      | .go _ s' f' | .fork _ _ _ _ _ s' f' => still s' f' with
    | some (.go next s' f') => ways a guards enter initial fuel next (tidy a s') f'
    | some (.fork closed l r taken fall s' f') =>
      let s' := tidy a s'
      match decided closed l r with
      | some true => ways a guards enter initial fuel taken s' f'
      | some false => ways a guards enter initial fuel fall s' f'
      | none => do
        let y ← ways a guards enter initial fuel taken s' f'
        let n ← ways a guards enter initial fuel fall s' f'
        return .ftest closed l r y n
    | none =>
    -- An integer instruction may write the flags both sides share.
    let f := {f with compared := none}
    match (a.step pc s).filter fun
      | .go _ s' | .emit _ _ s' | .fork _ _ _ s' => still s' f
      | _ => true with
    | some (.go next s') => ways a guards enter initial fuel next (tidy a s') f
    | some (.emit (.load (.image addr) n) next s') =>
      if addr ≥ 0 && guards.contains (addr.toNat, n) then
        ways a guards enter initial fuel next (tidy a (quiet s s')) f
      else here
    | some (.fork c yes no s') =>
      let s' := tidy a s'
      match known c with
      | some true => ways a guards enter initial fuel yes s' f
      | some false => ways a guards enter initial fuel no s' f
      | none => do
        let y ← ways a guards enter initial fuel yes s' f
        let n ← ways a guards enter initial fuel no s' f
        return .test {c with a := fold c.a, b := fold c.b} y n
    | _ => here

/-- A frame slot among the floating-point registers of a `Way`'s result:
    a register is below 256, a slot at offset `o` is `256 + o`. -/
def slotName (o : Int) : Nat := 256 + o.toNat

/-- Where a `Way` leads from a state of the registers: the place, and
    each register it changed with its new number. A register that is a
    copy of another holds what that one holds, an address of the image
    is that address, and any other has to be a word. One that is none
    of these is unknown from there on. A test has to be on words. The
    floating-point registers and frame slots it wrote come with their
    numbers. -/
def Way.go (stack : Nat) (s : CPU) (fl : Floats) :
    Way → Option (Nat × List (Nat × Option Nat) × List (Nat × Option Fv))
  | .stop pc regs floats slots => some (pc, regs.map (fun (r, v) =>
      (r, match v with
        | .arg k => s.get k
        | .image at_ => if at_ ≥ 0 then some (HaleCommand.relocated at_.toNat) else none
        | v => if wordy s v then some (v.eval stack (fun _ => 8) (env s)).toNat else none)),
      floats.map (fun (r, v) => (r, v.bind (·.settled stack s fl))) ++
        slots.map fun (o, v) => (slotName o, v.settled stack s fl))
  | .test c yes no =>
    if wordy s c.a && wordy s c.b then
      if c.holds stack (fun _ => 8) (env s) then yes.go stack s fl else no.go stack s fl
    else none
  | .ftest closed l r taken fall => do
    let x ← l.number stack s fl
    let y ← r.number stack s fl
    if (if closed then decide (x ≤ y) else decide (x < y)) then taken.go stack s fl
    else fall.go stack s fl

/-- From after a cell along the `Way`: the machine at the next cell, or
    where the teardown starts, and the place. The flags are unknown
    there, and no register keeps a low byte without its word. `fl` is
    the floating-point registers as numbers. -/
def between (t : Target) (im : Image) (way : Way) (s : CPU) (fl : Floats) :
    Option (CPU × Floats × Nat) := do
  let (p, changed, numbers) ← way.go t.stack s fl
  let regs := changed.filterMap (fun (r, v) => v.map fun v => (r, v)) ++
    s.regs.filter fun (r, _) => !changed.any (·.1 == r)
  -- A floating-point register the code wrote without a number on this
  -- machine has none from here on.
  let regsN := numbers.filter (·.1 < 256)
  let slotsN := (numbers.filter (·.1 ≥ 256)).map fun (n, v) => ((n - 256 : Nat) : Int) |> fun o => (o, v)
  -- A slot the code wrote has to have a number.
  let slots ← slotsN.mapM fun (o, v) => v.map fun v => (o, v)
  let known := regsN.filterMap fun (r, v) => v.map fun v => (r, v)
  let fl : Floats :=
    { fl with
      regs := known ++ fl.regs.filter (fun e => !regsN.any (·.1 == e.1))
      lost := fl.lost ++ (regsN.filter (·.2.isNone)).map (·.1)
      compared := none
      masks := []
      -- What the code between cells wrote to a register is its low lane
      -- only: a way carries no upper lane.
      halves := (fl.halves ++ regsN.map (·.1)).eraseDups }
  -- The numbers stored to the frame are in the machine's memory.
  let sp ← s.get t.stack
  let world := storeNumbers s.world sp slots
  return ({s with pc := im.start + p, regs, low := [], order := none, vector := none,
                  zeros := [], world}, fl, p)

/-- The registers of a cell as words. One the cell reads has to be a
    known word. -/
def frame (registers : Nat) (c : Cell) (s : CPU) : Option (List W) := do
  guard (c.reads.all fun r => (s.get r).any (· < HaleCommand.queue))
  return (List.range registers).map fun r => BitVec.ofNat 64 ((s.get r).getD 0)

/-- The cells, one after another. At each the pinned registers hold
    their addresses. After each, what the cell wrote is unknown. The
    code after the last cell is left to the teardown. -/
def cells (t : Target) (a : Arch) (im : Image) (c : Cell) (way : Way) (pins : List (Nat × Nat))
    (enter : Nat) : Nat → CPU → Floats → List (List W × List (Nat × Rat)) →
      Option (CPU × Floats × List (List W × List (Nat × Rat)))
  | 0, _, _, _ => none
  | n+1, s, fl, frames => do
    guard (s.pc == im.start + enter)
    guard (pins.all fun (r, at_) => s.get r == some (HaleCommand.relocated at_))
    let f ← frame a.registers c s
    -- The floating-point registers as numbers at the cell's start.
    let sp ← s.get t.stack
    -- The slots the cell reads hold numbers in the machine's memory.
    let slotted ← c.slotReads.mapM fun o => do
      pure (slotName o, ← HaleRound.ofBits (← HaleCommand.load (HaleCommand.offset sp o) 8 s.world.memory))
    let numbers := (fl.regs.filterMap fun (r, v) => v.literal.map fun x => (r, x)) ++ slotted
    let below := s.world.forget (HaleCommand.stack - 65536) sp
    let world := match c.writes with
      | some ws => ws.foldl (fun w (o, n) =>
          w.forget (HaleCommand.offset sp o) (HaleCommand.offset sp o + n)) below
      | none => s.world.forget (HaleCommand.stack - 65536) (sp + c.span)
    let after : CPU :=
      {s with pc := im.start + c.leave,
              regs := (t.stack :: c.kept).filterMap fun r => (s.get r).map fun v => (r, v),
              low := [], order := none, vector := none, zeros := [], world}
    -- After the cell, a floating-point register it left as it found it
    -- holds the same number. Any other has none.
    let flAfter : Floats :=
      { fl with
        regs := fl.regs.filter (fun e => c.floats.contains e.1)
        lost := (List.range a.floatCount).filter (fun r => !c.floats.contains r)
        compared := none
        masks := []
        lanes := []
        -- The print is a call: a register the cell keeps has its low
        -- lane only.
        halves := c.floats }
    let (next, fl', p) ← between t im way after flAfter
    if n == 0 then
      -- The loops are done: what follows is the teardown.
      guard (p != enter)
      return (next, fl', (f, numbers) :: frames)
    guard (p == enter)
    cells t a im c way pins enter n next fl' ((f, numbers) :: frames)

/-- The floating-point side `main` is entered with: closed, with the
    caller's number in each register `main` has to leave as it found. -/
def Target.entryFloats (t : Target) : Floats :=
  -- The caller's upper lanes of those registers are its own.
  {open_ := false, regs := t.floatSaved.map fun r => (r, .saved r), halves := t.floatSaved}

/-- From where the loops end to the return of `main`, on numbers. The
    floating-point instructions are run here, the rest by the command
    reader, and a call leaves only the floating-point registers it keeps.
    At the return, each register `main` has to leave as it found holds
    the caller's number again. The command reader then finishes. -/
def teardown (t : Target) (im : Image) : Nat → CPU → Floats → Option HaleCommand.Result
  | 0, _, _ => none
  | fuel+1, s, fl =>
    let a := t.arch im
    if t.returns im s then do
      guard (t.floatSaved.all fun r => fl.regs.lookup r == some (.saved r))
      t.finish im s
    else match t.call im s with
    | some _ =>
      (t.step im s).bind fun s => teardown t im fuel s (fl.called a.floatKeep a.floatCount)
    | none =>
      match floatOn t.stack a im s fl with
      | some (s, fl) => teardown t im fuel s fl
      | none => match t.floatFrame im s fl with
        | some (s, fl) => teardown t im fuel s fl
        | none =>
          match (t.step im s).orElse fun _ => wordsOn a im s with
          | some s => teardown t im fuel s {fl with compared := none}
          | none => none

/-- The execution of the linked command: the header lines, the cell,
    one frame of registers for each of `height * width` cells, and the
    exit code. `draw` is the draw routine, `enter` the first
    instruction of the cell as an offset in `main`, and `data` the
    read-only bytes of the image at the addresses `main` forms. The
    first two are checked by what the code then does. `quiet` lists
    calls a cell may make that are no event of it. -/
def read (t : Target) (im : Image) (draw : Nat)
    (data : List (Nat × Nat × Nat)) (header : List String) (axes : List Nat)
    (bound draws enter : Nat) (quiet : List Int := []) : Option Execution := do
  let [height, width] := axes | none
  guard (height > 0 && width > 0 && bound > 0 && bound < 2^63 && draws > 0)
  let a := t.arch im
  let (first, fl) ← start t im (im.start + enter) 4096 {t.initial im with data} t.entryFloats header
  let pins := (List.range a.registers).filterMap fun r =>
    match first.get r with
    | some v => if v ≥ HaleCommand.relocated 0 && v < HaleCommand.resolver 0
        then some (r, v - HaleCommand.relocated 0) else none
    | none => none
  let c ← cell a im draw bound draws pins enter quiet
  guard (holds im first c.format decimal)
  -- The code between cells is read once, from where a cell leaves
  -- off, with the pinned registers as the addresses the cell left
  -- them holding.
  guard (pins.all fun (r, _) => c.kept.contains r)
  let initial : State := tidy a {sp := depth, regs := pins.map fun (r, at_) => (r, .image at_)}
  let way ← ways a im.guards enter initial 4096 c.leave initial {}
  let (last, flLast, frames) ← cells t a im c way pins enter (height * width) first fl []
  -- The teardown runs on numbers from its first call to the return
  -- of `main`. A draw is no service and a further line would be a
  -- second observation, so neither is followed there. The command
  -- reader's world has one printed word between the start of the
  -- runtime and the teardown. Here the lines are this reading's own
  -- account, so the world has to have its queue installed and nothing
  -- printed, and it is put in the state after a print with a word
  -- that nothing reads.
  guard ((last.world.phase == .installed || last.world.phase == .ready) &&
    last.world.observed.isNone && !last.world.active)
  let world := {last.world with phase := .printed,
                                observed := some ⟨.signed 0, [], last.world.commits, 0⟩}
  let result ← teardown t im 4096 {last with world} flLast
  return ⟨header, bound, draws, c.terms, frames.reverse.map (·.1), result.exitCode⟩

end Native
end HaleRaster
