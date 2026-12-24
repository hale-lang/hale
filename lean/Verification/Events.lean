/- What a piece of linked code does that another party can see, as a
   tree: the loads, stores and calls it makes, the tests it branches
   on, and how it ends. A word is a term over the registers at entry,
   the values loaded and the results of calls. `Tree.run` is the
   meaning: the events of one execution and its end, for one state of
   the machine at entry and one answer to every load and call.

   Nothing here reads an instruction. A reader for a target builds the
   tree, and every obligation on linked code is a statement about
   `Tree.run`, so the same statement serves any reader. What a reader
   has to supply with the tree is how the target represents things:
   which number names the stack pointer, and which the registers the
   arguments arrive in. A word is 64 bits. -/
namespace HaleTrace

/-- How two values are compared: equal, signed less, or signed at most. -/
inductive Rel where
  | eq
  | lt
  | le
  deriving DecidableEq, Repr

/-- A word a register can hold. `add`, `sub` and `mul` wrap. `pick` is
    `t` where `a` and `b` compare as `rel` at `bytes` bytes, and `f`
    elsewhere: a conditional move. -/
inductive Term where
  | arg (r : Nat)
  | lit (n : Nat)
  | frame (off : Int)
  | image (a : Int)
  | plus (base : Term) (d : Int)
  | read (site : Nat)
  | result (site : Nat)
  | fresh (n : Nat)
  | add (a b : Term)
  | sub (a b : Term)
  | mul (a b : Term)
  | band (a b : Term)
  | bor (a b : Term)
  | bxor (a b : Term)
  | shl (a : Term) (n : Nat)
  | shr (a : Term) (n : Nat)
  | pick (bytes : Nat) (rel : Rel) (a b t f : Term)
  deriving DecidableEq, Repr

inductive Event where
  | load (addr : Term) (bytes : Nat)
  | store (addr : Term) (bytes : Nat) (value : Term)
  | call (target : Int) (args : List Term) (passed : List (Int × Nat × Term))
  deriving DecidableEq, Repr

/-- `a` and `b` compared as `bytes`-wide values. The signed orders are
    read only on whole words. -/
structure Test where
  bytes : Nat
  a : Term
  b : Term
  rel : Rel
  deriving DecidableEq, Repr

/-- `ret` carries the word left in the return register. -/
inductive Tree where
  | step (e : Event) (rest : Tree)
  | branch (c : Test) (equal other : Tree)
  | ret (value : Term)
  | halt
  | stuck (pc : Nat)
  deriving Repr

/-- Whether a word is an address in the frame, or is computed from one. -/
def Term.hasFrame : Term → Bool
  | .frame _ => true
  | .plus b _ => b.hasFrame
  | .add a b => a.hasFrame || b.hasFrame
  | .sub a b => a.hasFrame || b.hasFrame
  | .mul a b => a.hasFrame || b.hasFrame
  | .band a b => a.hasFrame || b.hasFrame
  | .bor a b => a.hasFrame || b.hasFrame
  | .bxor a b => a.hasFrame || b.hasFrame
  | .shl a _ => a.hasFrame
  | .shr a _ => a.hasFrame
  | .pick _ _ a b t f => a.hasFrame || b.hasFrame || t.hasFrame || f.hasFrame
  | _ => false

/-- `t` shifted left by `n` bits, as sums. -/
def Term.doubled : Term → Nat → Term
  | t, 0 => t
  | t, n+1 => .add (t.doubled n) (t.doubled n)

/-- `t` moved by `d`. An address in the frame or the image stays one,
    and a displacement of nothing leaves the term as it was. -/
def Term.offset (t : Term) (d : Int) : Term :=
  match t with
  | .frame o => .frame (o+d)
  | .image a => .image (a+d)
  | .plus b e => if e+d == 0 then b else .plus b (e+d)
  | t => if d == 0 then t else .plus t d

/-! ### What a tree does when it runs -/

abbrev W := BitVec 64

/-- What the machine supplies that the wrapper does not determine: the
    registers at entry, the word each load returned and each call
    returned, by event number, and the values the reader does not
    follow. -/
structure Env where
  reg : Nat → W
  oracle : Nat → W
  fresh : Nat → W

def mask (bytes : Nat) : W :=
  if bytes ≥ 8 then BitVec.allOnes 64 else BitVec.ofNat 64 (2^(8*bytes) - 1)

/-- Two words compared. Equality is of the low `bytes` bytes. The
    signed orders are of the whole words. -/
def Rel.test (rel : Rel) (bytes : Nat) (x y : W) : Bool :=
  match rel with
  | .eq => (x &&& mask bytes) == (y &&& mask bytes)
  | .lt => x.slt y
  | .le => x.sle y

/-- `sp` names the stack pointer register. `w` gives the width of the
    load at each event so far: a load returns only that many bytes. -/
def Term.eval (sp : Nat) (w : Nat → Nat) (e : Env) : Term → W
  | .arg r => e.reg r
  | .lit n => BitVec.ofNat 64 n
  | .frame off => e.reg sp + BitVec.ofInt 64 off
  | .image a => BitVec.ofInt 64 a
  | .plus b d => b.eval sp w e + BitVec.ofInt 64 d
  | .read s => e.oracle s &&& mask (w s)
  | .result s => e.oracle s
  | .fresh n => e.fresh n
  | .add a b => a.eval sp w e + b.eval sp w e
  | .sub a b => a.eval sp w e - b.eval sp w e
  | .mul a b => a.eval sp w e * b.eval sp w e
  | .band a b => a.eval sp w e &&& b.eval sp w e
  | .bor a b => a.eval sp w e ||| b.eval sp w e
  | .bxor a b => a.eval sp w e ^^^ b.eval sp w e
  | .shl a n => a.eval sp w e <<< n
  | .shr a n => a.eval sp w e >>> n
  | .pick bytes rel a b t f =>
    if rel.test bytes (a.eval sp w e) (b.eval sp w e) then t.eval sp w e else f.eval sp w e

def Test.holds (sp : Nat) (w : Nat → Nat) (e : Env) (c : Test) : Bool :=
  c.rel.test c.bytes (c.a.eval sp w e) (c.b.eval sp w e)

/-- One thing the wrapper did, with the words involved. -/
inductive Did where
  | load (addr : W) (bytes : Nat) (value : W)
  | store (addr : W) (bytes : Nat) (value : W)
  | call (target : Int) (args : List W) (passed : List (W × Nat × W)) (result : W)
  deriving DecidableEq

inductive End where
  | ret
  | halt
  | stuck
  deriving DecidableEq

def Event.did (sp : Nat) (w : Nat → Nat) (e : Env) (site : Nat) : Event → Did
  | .load a bytes => .load (a.eval sp w e) bytes (e.oracle site &&& mask bytes)
  | .store a bytes v => .store (a.eval sp w e) bytes (v.eval sp w e &&& mask bytes)
  | .call t args passed =>
    .call t (args.map fun a => a.eval sp w e)
      (passed.map fun p => (e.reg sp + BitVec.ofInt 64 p.1, p.2.1, p.2.2.eval sp w e))
      (e.oracle site)

def Event.width : Event → Nat
  | .load _ bytes => bytes
  | _ => 8

/-- The events of one execution and how it ended. `site` numbers the
    events along the path. -/
def Tree.run (sp : Nat) (e : Env) : Tree → Nat → (Nat → Nat) → List Did × End
  | .ret _, _, _ => ([], .ret)
  | .halt, _, _ => ([], .halt)
  | .stuck _, _, _ => ([], .stuck)
  | .branch c y n, site, w => if c.holds sp w e then y.run sp e site w else n.run sp e site w
  | .step ev rest, site, w =>
    let r := rest.run sp e (site+1) (fun s => if s = site then ev.width else w s)
    (ev.did sp w e site :: r.1, r.2)

/-- The word a run leaves in the return register. A run that halts or
    leaves the reader's fragment returns none. -/
def Tree.value (sp : Nat) (e : Env) : Tree → Nat → (Nat → Nat) → Option W
  | .ret v, _, w => some (v.eval sp w e)
  | .halt, _, _ => none
  | .stuck _, _, _ => none
  | .branch c y n, site, w =>
    if c.holds sp w e then y.value sp e site w else n.value sp e site w
  | .step ev rest, site, w =>
    rest.value sp e (site+1) (fun s => if s = site then ev.width else w s)

/-- A run returns a word exactly when it returns. -/
theorem value_isSome (sp : Nat) (e : Env) (t : Tree) :
    ∀ (site : Nat) (w : Nat → Nat),
      (t.value sp e site w).isSome = true ↔ (t.run sp e site w).2 = .ret := by
  induction t with
  | ret v => intros; simp [Tree.value, Tree.run]
  | halt => intros; simp [Tree.value, Tree.run]
  | stuck pc => intros; simp [Tree.value, Tree.run]
  | branch c y n ihy ihn =>
    intro site w
    unfold Tree.value Tree.run
    split
    · exact ihy site w
    · exact ihn site w
  | step ev rest ih =>
    intro site w
    unfold Tree.value Tree.run
    exact ih (site+1) _

end HaleTrace
