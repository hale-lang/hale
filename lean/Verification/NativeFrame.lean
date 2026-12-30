/- The straight-line native callers around a retained worker: functions
   that open their own subregion, call source functions and copy what
   they return into the caller's arena. A caller's tree, as a native
   reader builds it, is evaluated into a source term over the caller's
   own parameters. Nothing here runs a callee: a call is the source
   function applied to the words the caller passes it, and a deep copy
   is the image it copies. What a callee or a copy computes is the
   worker's own theorem.

   The evaluation is symbolic: a term is about every value of the
   caller's arguments, not one run. A tree with a load, a branch or a
   word computed by arithmetic is not evaluated here.

   The calling convention is the hale arena ABI: the first argument is
   the caller's arena, the source parameters follow in order, and the
   result comes back in the return register. A constructor value is the
   address of an eight-byte cell holding the address of the constructor:
   a four-byte tag, then each field in eight bytes. -/
namespace HaleNative.Frame
open HaleTrace

/-- A source term over the caller's parameters. A constructor names its
    family, for the source's typing, and its tag. The linked image has
    the tag alone, so an evaluated constructor names family 0 and two
    constructors compare by tag and fields. -/
inductive Val where
  | param (i : Nat)
  | word (n : Nat)
  | app (f : Nat) (args : List Val)
  | ctor (family tag : Nat) (fields : List Val)
  deriving Repr

/- Equality by structural recursion, so that the kernel can decide it.
   The derived instance for a nested type does not reduce there. -/
mutual
def Val.beq : Val → Val → Bool
  | .param i, .param j => i == j
  | .word m, .word n => m == n
  | .app f xs, .app g ys => f == g && Val.beqs xs ys
  | .ctor _ s xs, .ctor _ t ys => s == t && Val.beqs xs ys
  | _, _ => false
  termination_by structural x => x
def Val.beqs : List Val → List Val → Bool
  | [], [] => true
  | x :: xs, y :: ys => Val.beq x y && Val.beqs xs ys
  | _, _ => false
  termination_by structural x => x
end

instance : BEq Val := ⟨Val.beq⟩

/-- The arena services a caller may use. -/
inductive Service where
  | create
  | caller
  | release
  | alloc
  deriving DecidableEq, Repr

/-- A linked routine of a source function: its index in the source and
    the number of words it takes after the arena. -/
structure Callee where
  fn : Nat
  arity : Nat
  deriving DecidableEq, Repr

/-- What the linked file names: services, routines and copiers, by
    address, and the registers arguments arrive in, in order (then the
    stack's words). The first is the caller's arena. -/
structure Linked where
  order : List Nat
  services : List (Int × Service)
  routines : List (Int × Callee)
  copies : List Int
  /-- The family each copier copies, by its address (a copier folded with
      another's is listed once for each family it serves): a copy is the
      image it copies only of a value of that family. -/
  copyFamilies : List (Int × Nat) := []
  /-- The family each linked function returns, by its index. -/
  results : List (Nat × Nat) := []
  /-- The family each source parameter is of, by its index. -/
  params : List (Nat × Nat) := []
  /-- The caller's declared scalar-word parameters, by index. A parameter
      in neither this list nor `params` is no value: one past the arity, or
      of a sort the row does not declare. -/
  words : List Nat := []
  /-- Each copied family's constructors, as the source declares them: for
      each tag, each field's family, or none for a word. -/
  fields : List (Nat × List (List (Option Nat))) := []
  deriving Repr

/-- What an event's site holds. -/
inductive Slot where
  | val (v : Val)
  | block (size : Nat)
  | region
  | done
  deriving Repr

structure State where
  slots : List (Nat × Slot) := []
  -- (block site, offset, bytes, word)
  writes : List (Nat × Nat × Nat × Term) := []
  -- Open subregions, innermost first.
  scopes : List Nat := []
  site : Nat := 0
  deriving Repr

/-- A block at `p` of the stated size, by the site that allocated it. -/
def State.block (s : State) (p : Term) : Option (Nat × Nat) :=
  match p with
  | .result k => match s.slots.lookup k with
    | some (.block n) => some (k, n)
    | _ => none
  | _ => none

/-- The one word written at `off` of block `b`, `bytes` wide. -/
def State.written (s : State) (b off bytes : Nat) : Option Term :=
  match s.writes.filter (fun w => w.1 == b && w.2.1 == off) with
  | [w] => if w.2.2.1 == bytes then some w.2.2.2 else none
  | _ => none

/-- The caller's arena, as a word. -/
def Linked.arena (l : Linked) : Term := .arg (l.order.headD 0)

/-- The source parameter a register at entry holds. The arena is none. -/
def Linked.param (l : Linked) (r : Nat) : Option Nat :=
  match l.order.idxOf? r with
  | some (i+1) => some i
  | _ => none

/-- A word as a source term. The arena is no value. A block is a value
    only as a constructor: an eight-byte cell holding the address of a
    block with a tag and every field written, and nothing else. -/
def State.value (l : Linked) (s : State) : Nat → Term → Option Val
  | _, .arg r => (l.param r).bind fun i =>
    if l.words.contains i || (l.params.lookup i).isSome then some (.param i) else none
  | _, .lit n => some (.word n)
  | 0, _ => none
  | fuel+1, .result k => match s.slots.lookup k with
    | some (.val v) => some v
    | some (.block 8) => do
      let .result n ← s.written k 0 8 | none
      let some (.block size) := s.slots.lookup n | none
      guard (size ≥ 4 && (size - 4) % 8 == 0)
      let fields := (size - 4) / 8
      -- Exactly the tag and the fields.
      guard ((s.writes.filter (·.1 == n)).length == fields + 1)
      guard ((s.writes.filter (·.1 == k)).length == 1)
      let .lit tag ← s.written n 0 4 | none
      let vs ← (List.range fields).mapM fun j => do
        s.value l fuel (← s.written n (4 + 8*j) 8)
      return .ctor 0 tag vs
    | _ => none
  | _, _ => none

/-- An address in a block: its site and the offset. -/
def State.place (s : State) (a : Term) : Option (Nat × Nat) :=
  match a with
  | .plus p d => do
    let (b, n) ← s.block p
    guard (0 ≤ d && d.toNat < n)
    return (b, d.toNat)
  | p => do
    let (b, _) ← s.block p
    return (b, 0)

def State.put (s : State) (slot : Slot) : State :=
  {s with slots := (s.site, slot) :: s.slots, site := s.site + 1}

/-- The family a value is of, when the linked names give it: a linked
    function's result, a source parameter. A word has none. -/
def Linked.family (l : Linked) : Val → Option Nat
  | .app f _ => l.results.lookup f
  | .param i => l.params.lookup i
  | _ => none

/-- A word: a literal, a declared scalar-word parameter, or a linked
    function's result of no family. -/
def Linked.word (l : Linked) : Val → Bool
  | .word _ => true
  | .param i => l.words.contains i
  | .app f _ => (l.results.lookup f).isNone && l.routines.any (·.2.fn == f)
  | _ => false

/-- Whether a value is of family `k`: one whose family the linked names
    give, or a node the code built that is one of `k`'s constructors as the
    source declares it, each word field a word and each child field of its
    declared family. -/
def Linked.isOf (l : Linked) : Nat → Nat → Val → Bool
  | 0, _, _ => false
  | n+1, k, .ctor _ t xs =>
    match (l.fields.lookup k).bind (·[t]?) with
    | some fs => fs.length == xs.length && (fs.zip xs).all fun
        | (none, x) => l.word x
        | (some d, x) => l.isOf n d x
    | none => false
  | _+1, k, v => l.family v == some k

/-- One event of the caller. -/
def step (l : Linked) (s : State) : Event → Option State
  | .store a bytes v => do
    let (b, off) ← s.place a
    let (_, n) ← s.block (.result b)
    guard (off + bytes ≤ n)
    -- A block is written once at each place, with nothing overlapping.
    guard (s.writes.all fun w => w.1 != b || w.2.1 + w.2.2.1 ≤ off || off + bytes ≤ w.2.1)
    return {s with writes := (b, off, bytes, v) :: s.writes, site := s.site + 1}
  | .load _ _ => none
  | .call t args _ =>
    match l.services.lookup t with
    | some .create => do
      guard (args.head? == some l.arena)
      return {s.put .region with scopes := s.site :: s.scopes}
    | some .caller => do
      guard (args.head? == some l.arena)
      return s.put .done
    | some .release => do
      let r :: rest := s.scopes | none
      guard (args.head? == some (.result r))
      return {s.put .done with scopes := rest}
    | some .alloc => do
      -- Allocations are in the caller's arena.
      let a :: .lit n :: _ := args | none
      guard (a == l.arena)
      return s.put (.block n)
    | none =>
      if l.copies.contains t then do
        -- A copy into the caller's arena is the image it copies, of a value
        -- of the family that copier copies, as that copier's own checked
        -- reading has it of every image of its family.
        let x :: a :: _ := args | none
        guard (a == l.arena)
        let v ← s.value l 64 x
        guard ((l.copyFamilies.filter (·.1 == t)).any fun (_, k) => l.isOf 16 k v)
        return s.put (.val v)
      else do
        let c ← l.routines.lookup t
        let a :: rest := args | none
        guard (a == l.arena && rest.length ≥ c.arity)
        let vs ← (rest.take c.arity).mapM (s.value l 64)
        return s.put (.val (.app c.fn vs))

/-- The source term a caller returns, with every subregion closed. -/
def run (l : Linked) : Nat → State → Tree → Option Val
  | 0, _, _ => none
  | fuel+1, s, .step e rest => do run l fuel (← step l s e) rest
  | _, s, .ret v => do
    guard s.scopes.isEmpty
    s.value l 64 v
  | _, _, _ => none

def evaluate (l : Linked) (t : Tree) : Option Val := run l 4096 {} t

/-! ### Source definitions that unfold

A source function whose equations are one term built from its
parameters, words, constructors and calls is unfolded into its callers,
on both sides of the comparison. The compiler may inline it or call it;
either way the term is the same. A recursive function, and one with
arithmetic or a branch, stays an application. -/

/- A body with the arguments of a call put for its parameters, by
   structural recursion so that the kernel can reduce it. -/
mutual
def Val.subst (args : List Val) : Val → Val
  | .param i => args.getD i (.param i)
  | .word n => .word n
  | .app f xs => .app f (Val.substs args xs)
  | .ctor k t xs => .ctor k t (Val.substs args xs)
  termination_by structural v => v
def Val.substs (args : List Val) : List Val → List Val
  | [] => []
  | x :: xs => Val.subst args x :: Val.substs args xs
  termination_by structural v => v
end

/-- Every call of a function in `defs` replaced by its body, inside out.
    `fuel` bounds the depth; the bodies have no cycle among them. -/
def Val.unfold (defs : List (Nat × Val)) : Nat → Val → Val
  | 0, v => v
  | fuel+1, .app f xs =>
    let ys := xs.map (Val.unfold defs fuel)
    match defs.lookup f with
    | some body => Val.unfold defs fuel (body.subst ys)
    | none => .app f ys
  | fuel+1, .ctor k t xs => .ctor k t (xs.map (Val.unfold defs fuel))
  | _, v => v

/-- A linked caller computes the term of the source function it was
    compiled from: what its tree evaluates to and the function's own
    body agree once every definition in `defs` is unfolded. -/
def agrees (l : Linked) (defs : List (Nat × Val)) (t : Tree) (body : Val) : Bool :=
  match evaluate l t with
  | some v => v.unfold defs 64 == body.unfold defs 64
  | none => false

end HaleNative.Frame
