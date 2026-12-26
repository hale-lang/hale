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
    (pc : Nat) (s : State) : Option HaleTrace.Next :=
  let near : Option HaleTrace.Next := do
    let bytes ← (List.range width).mapM fun i => im.fetch (im.start + pc + i) 1
    match step (im.start + pc) bytes 0 s with
    | some (.go next s') => some (.go (pc + next) s')
    | some (.emit e next s') => some (.emit e (pc + next) s')
    | _ => none
  near.orElse fun _ => step im.start (bytesOf im) pc s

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

/-- The stack pointer a cell is read with, as an offset below the top
    of the frame it works in. A cell stores above it and has it back
    in place at the print. -/
def depth : Int := -4096

/-- The end of the highest slot in a state's frame, in bytes above the
    cell's stack pointer. -/
def extent (s : State) : Nat :=
  s.frame.foldl (fun n (o, bytes, _) => max n (o - depth + bytes).toNat) 0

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
    Nat → Nat → State → Nat → Option (Nat × State × Nat)
  | 0, _, _, _ => none
  | fuel+1, pc, s, top =>
    if (a.call pc).isSome || stop.any (pc ≥ ·) then some (pc, s, top) else
    match (a.step pc s).filter fun
      | .go _ s' | .emit _ _ s' | .fork _ _ _ s' => scalar s'
      | _ => true with
    | some (.go next s') => reach a guards stop fuel next (tidy a s') (max top (extent s'))
    | some (.emit (.load (.image addr) n) next s') =>
      if addr ≥ 0 && guards.contains (addr.toNat, n) then
        reach a guards stop fuel next (tidy a (quiet s s')) (max top (extent s'))
      else none
    | some (.fork c yes no s') =>
      let top := max top (extent s')
      let s' := tidy a s'
      match known c with
      | some true => reach a guards stop fuel yes s' top
      | some false => reach a guards stop fuel no s' top
      | none =>
        let met : Option (Nat × State × Nat) := do
          guard (pc < yes && pc < no)
          let (p, x, u) ← reach a guards (some (max yes no)) fuel (min yes no) s' top
          guard (p ≥ max yes no)
          let (q, y, v) ← reach a guards (some p) fuel (max yes no) s' top
          guard (p == q)
          -- `x` is the side that started lower.
          let s ← if yes ≤ no then join a c x y else join a c y x
          return (p, s, max u v)
        match met with
        | some (p, s, top) => reach a guards stop fuel p s top
        | none =>
          match reach a guards stop fuel yes s' top, reach a guards stop fuel no s' top with
          | some (p, x, u), some (q, y, v) =>
            if p == q then (join a c x y).map fun s => (p, s, max u v) else none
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

/-- The draws of a cell, from a place to the call that prints. Each draw
    is a call of the draw routine with the bound as its argument. A
    call of an address in `quiet` is no event of the cell: after it the
    registers a call may change are words nothing is known of, the
    result among them, and the registers a call keeps and the frame are
    as they were. What such a routine does elsewhere is for whoever
    gives the list to account for. `ends` says which call ends the
    cell, once all its draws are made. -/
def drawn (a : Arch) (im : Image) (draw : Int) (bound count : Nat) (quiet : List Int)
    (ends : Int → Bool) :
    Nat → Nat → Nat → State → Nat → Option (Nat × State × Nat)
  | 0, _, _, _, _ => none
  | fuel+1, k, pc, s, top =>
    match reach a im.guards none 4096 pc s top with
    | none => none
    | some (p, s, top) =>
      match a.call p with
      | none => none
      | some (target, next) =>
        if target == draw then
          if k < count && fold (s.get a.first) == .lit bound then
            let regs := (List.range a.registers).map fun r =>
              (r, if r == 0 then HaleTrace.Term.arg (drawAt k)
                  else if a.keep.contains r then s.get r else .fresh (64*k + r))
            drawn a im draw bound count quiet ends fuel (k+1) next
              {s with regs, flags := none, carry := none, lanes := []} top
          else none
        else if k == count && ends target then some (p, s, top)
        else if quiet.contains target then
          -- The unknown words of this call are named past those of the
          -- draws, by how many such calls came before it.
          let regs := (List.range a.registers).map fun r =>
            (r, if a.keep.contains r then s.get r
                else .fresh (64 * (count + 1 + s.site) + r))
          drawn a im draw bound count quiet ends fuel k next
            {s with regs, flags := none, carry := none, lanes := [], site := s.site + 1} top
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
    cell that prints is built on, for a cell that ends another way. -/
def body (a : Arch) (im : Image) (draw : Int) (bound count : Nat) (pins : List (Nat × Nat))
    (enter : Nat) (quiet : List Int) (ends : Int → Bool) (slots : List (Nat × Nat × Nat)) :
    Option (Nat × State × Nat) :=
  let initial := entered a pins slots
  drawn a im draw bound count quiet ends (count + 257) 0 enter initial (extent initial)

/-- Read the cell at `enter`, which ends in the print of its line.
    `pins` are the registers read as addresses of the image. -/
def cell (a : Arch) (im : Image) (draw : Int) (bound count : Nat) (pins : List (Nat × Nat))
    (enter : Nat) (quiet : List Int := []) : Option Cell := do
  let initial := entered a pins []
  let (p, s, span) ← body a im draw bound count pins enter quiet
    (fun target => target ≥ 0 && im.services.lookup target.toNat == some .print) []
  let (_, leave) ← a.call p
  let .image format := fold (s.get a.first) | none
  guard (format ≥ 0 && im.formats.contains format.toNat && a.ready s && s.sp == depth)
  let total ← a.printed s
  let order := (List.range count).map drawAt ++ List.range a.registers
  let e ← HaleTrace.Term.expr order (fold total)
  let terms ← split count e
  let kept := a.keep.filter fun r => fold (s.get r) == initial.get r
  return ⟨terms, (others count e).eraseDups, kept, span, format.toNat, leave⟩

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

/-- Run on numbers from the entry of `main` to the first cell, with the
    header lines taken as the calls write them. -/
def start (t : Target) (im : Image) (enter : Nat) :
    Nat → CPU → List String → Option CPU
  | 0, _, _ => none
  | fuel+1, s, lines =>
    if s.pc == enter then (if lines.isEmpty then some s else none) else
    match t.call im s with
    | some (target, length) =>
      match im.services.lookup target with
      | some role =>
        if role == .putLine || role == .print then
          match lines with
          | text :: rest => (line t im s role length text).bind fun s => start t im enter fuel s rest
          | [] => none
        else (t.step im s).bind fun s => start t im enter fuel s lines
      | none => (t.step im s).bind fun s => start t im enter fuel s lines
    | none => (t.step im s).bind fun s => start t im enter fuel s lines

/-- What the code after a cell does, as the tests it makes on the
    registers it is entered with and, at its end, the place it has come
    to and the registers it changed. -/
inductive Way where
  | stop (pc : Nat) (regs : List (Nat × Sym))
  | test (c : HaleTrace.Test) (yes no : Way)

/-- Read the code from a place as a `Way`, once, with the registers as
    inputs. It ends at the cell's first instruction, or in front of
    the first instruction that is a call, reads or writes memory other
    than a guard word, or is not followed here: there the runner on
    numbers takes over. No instruction it follows touches the stack. -/
def ways (a : Arch) (guards : List (Nat × Nat)) (enter : Nat) (initial : State) :
    Nat → Nat → State → Option Way
  | 0, _, _ => none
  | fuel+1, pc, s =>
    let here : Option Way :=
      if s.sp == initial.sp && s.frame == initial.frame && s.saved == initial.saved &&
          s.exposed == initial.exposed then
        some (.stop pc ((List.range a.registers).filterMap fun r =>
          let v := fold (s.get r)
          if v == initial.get r then none else some (r, v)))
      else none
    if pc == enter || (a.call pc).isSome then here else
    -- An instruction that moves the stack pointer or writes the frame
    -- is not followed here either: nothing this reading does to the
    -- stack could then be lost from view before the end.
    match (a.step pc s).filter fun
      | .go _ s' | .emit _ _ s' | .fork _ _ _ s' =>
        scalar s' && s'.sp == initial.sp && s'.frame == initial.frame &&
          s'.saved == initial.saved && s'.exposed == initial.exposed
      | _ => true with
    | some (.go next s') => ways a guards enter initial fuel next (tidy a s')
    | some (.emit (.load (.image addr) n) next s') =>
      if addr ≥ 0 && guards.contains (addr.toNat, n) then
        ways a guards enter initial fuel next (tidy a (quiet s s'))
      else here
    | some (.fork c yes no s') =>
      let s' := tidy a s'
      match known c with
      | some true => ways a guards enter initial fuel yes s'
      | some false => ways a guards enter initial fuel no s'
      | none => do
        let y ← ways a guards enter initial fuel yes s'
        let n ← ways a guards enter initial fuel no s'
        return .test {c with a := fold c.a, b := fold c.b} y n
    | _ => here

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

/-- Where a `Way` leads from a state of the registers: the place, and
    each register it changed with its new number. A register that is a
    copy of another holds what that one holds, an address of the image
    is that address, and any other has to be a word. One that is none
    of these is unknown from there on. A test has to be on words. -/
def Way.go (stack : Nat) (s : CPU) : Way → Option (Nat × List (Nat × Option Nat))
  | .stop pc regs => some (pc, regs.map fun (r, v) =>
      (r, match v with
        | .arg k => s.get k
        | .image at_ => if at_ ≥ 0 then some (HaleCommand.relocated at_.toNat) else none
        | v => if wordy s v then some (v.eval stack (fun _ => 8) (env s)).toNat else none))
  | .test c yes no =>
    if wordy s c.a && wordy s c.b then
      if c.holds stack (fun _ => 8) (env s) then yes.go stack s else no.go stack s
    else none

/-- From after a cell along the `Way`: the machine at the next cell, or
    where the teardown starts, and the place. The flags are unknown
    there, and no register keeps a low byte without its word. -/
def between (t : Target) (im : Image) (way : Way) (s : CPU) : Option (CPU × Nat) := do
  let (p, changed) ← way.go t.stack s
  let regs := changed.filterMap (fun (r, v) => v.map fun v => (r, v)) ++
    s.regs.filter fun (r, _) => !changed.any (·.1 == r)
  return ({s with pc := im.start + p, regs, low := [], order := none, vector := none,
                  zeros := []}, p)

/-- The registers of a cell as words. One the cell reads has to be a
    known word. -/
def frame (registers : Nat) (c : Cell) (s : CPU) : Option (List W) := do
  guard (c.reads.all fun r => (s.get r).any (· < HaleCommand.queue))
  return (List.range registers).map fun r => BitVec.ofNat 64 ((s.get r).getD 0)

/-- The cells, one after another. At each the pinned registers hold
    their addresses. After each, what the cell wrote is unknown. The
    code after the last cell is left to the teardown. -/
def cells (t : Target) (a : Arch) (im : Image) (c : Cell) (way : Way) (pins : List (Nat × Nat))
    (enter : Nat) : Nat → CPU → List (List W) → Option (CPU × List (List W))
  | 0, _, _ => none
  | n+1, s, frames => do
    guard (s.pc == im.start + enter)
    guard (pins.all fun (r, at_) => s.get r == some (HaleCommand.relocated at_))
    let f ← frame a.registers c s
    let sp ← s.get t.stack
    let after : CPU :=
      {s with pc := im.start + c.leave,
              regs := (t.stack :: c.kept).filterMap fun r => (s.get r).map fun v => (r, v),
              low := [], order := none, vector := none, zeros := [],
              world := s.world.forget (HaleCommand.stack - 65536) (sp + c.span)}
    let (next, p) ← between t im way after
    if n == 0 then
      -- The loops are done: what follows is the teardown.
      guard (p != enter)
      return (next, f :: frames)
    guard (p == enter)
    cells t a im c way pins enter n next (f :: frames)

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
  let first ← start t im (im.start + enter) 4096 {t.initial im with data} header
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
  let way ← ways a im.guards enter initial 4096 c.leave initial
  let (last, frames) ← cells t a im c way pins enter (height * width) first []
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
  let result ← t.finish im {last with world}
  return ⟨header, bound, draws, c.terms, frames.reverse, result.exitCode⟩

end Native
end HaleRaster
