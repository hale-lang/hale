/- Execution of ordered array effects. Pure regions use HaleIR.Program.
   Array parameters are resolved to their entry parameter positions.
   A call evaluates its actuals in its caller and receives the current
   memory. Its reply and resulting memory feed the continuation. -/
namespace HaleIR.Buffer.Source
open HaleCore

inductive Code : Nat → Type where
  | pure {n : Nat} (body : HaleIR.Program n) : Code n
  | range {n : Nat} (lo hi : Nat) (inclusive : Bool) (next : Code n) : Code n
  | iteration {n : Nat} (next : Code (n + 1)) : Code n
  | done {n : Nat} (next : Code n) : Code n
  | save {n : Nat} (x : Expr n .word) (next : Code (n + 1)) : Code n
  | load {n : Nat} (port : Nat) (index : Expr n .word) (next : Code (n + 1)) : Code n
  | store {n : Nat} (port : Nat) (index value : Expr n .word) (next : Code n) : Code n
  | call {n k : Nat} (fn : Fn) (body : Code k) (args : Fin k → Expr n .word)
      (next : Code (n + 1)) : Code n
  | branch {n : Nat} (p : Expr n .flag) (yes no : Code n) : Code n

variable {s : Shape} {v : View}

def address (widths : List (Option Nat)) (v : View) (p : Nat) (index : W) : Option Output :=
  let width := widths[p]?.join.getD 0
  let i := index.toInt
  if 0 ≤ i ∧ i.toNat < width then
    some ⟨v.base p, v.allocation p, width, i.toNat⟩
  else none

/-- The iterator supplies every range index once, in order. Only an
exhausted iterator can finish. An invalid access or failed call
propagates failure. -/
def execute (widths : List (Option Nat)) (codec : Codec v) :
    {n : Nat} → Code n → Inputs n → Memory → Option (List Nat) → Option (W × Memory)
  | _, .pure body, ρ, m, rest => if rest.isSome then none else some (body.run ρ, m)
  | _, .range lo hi inclusive next, ρ, m, rest =>
    let stop := if inclusive then hi + 1 else hi
    if rest.isSome then none else
      execute widths codec next ρ m (some (List.range' lo (stop - lo)))
  | _, .iteration next, ρ, m, rest =>
    match rest with
    | some (k :: ks) => execute widths codec next (Program.extend ρ (BitVec.ofNat 64 k)) m (some ks)
    | _ => none
  | _, .done next, ρ, m, rest =>
    match rest with
    | some [] => execute widths codec next ρ m none
    | _ => none
  | _, .save x next, ρ, m, rest => execute widths codec next (Program.extend ρ (eval ρ x)) m rest
  | _, .load p i next, ρ, m, rest => do
    let d ← address widths v p (eval ρ i)
    execute widths codec next (Program.extend ρ (d.word v m)) m rest
  | _, .store p i x next, ρ, m, rest => do
    let d ← address widths v p (eval ρ i)
    execute widths codec next ρ (put codec d m (eval ρ x)) rest
  | _, .call _ body args next, ρ, m, rest => do
    let (y, after) ← execute widths codec body (fun i => eval ρ (args i)) m none
    execute widths codec next (Program.extend ρ y) after rest
  | _, .branch p yes no, ρ, m, rest =>
    if eval ρ p then execute widths codec yes ρ m rest else execute widths codec no ρ m rest

structure Routine (s : Shape) where
  params : List Nat
  body : Code params.length

abbrev Semantics := ∀ v : View, Codec v → Memory → Option (W × Memory)

def Routine.run (r : Routine s) : Semantics :=
  fun v codec m => execute s.widths codec r.body (fun i => v.scalar (r.params.get i)) m none

/-- The observable is the entire return and memory pair, including
absence of either result. Each side uses the very same input memory. -/
def Projects (r : Routine s) (model : Semantics) : Prop :=
  ∀ v codec, RefinesBy (fun _ => True) (fun _ x y => x = y) (r.run v codec) (model v codec)

theorem Projects.transport {r : Routine s} {model : Semantics}
    (ok : Projects r model) {post : W → Memory → Prop} {codec : Codec v} {m : Memory}
    (h : ∃ y after, model v codec m = some (y, after) ∧ post y after) :
    ∃ y after, r.run v codec m = some (y, after) ∧ post y after := by
  rwa [ok v codec m True.intro]

open LittleEndian

structure Checked (r : Routine s) (model : Semantics) (value : Expr s.reads.length .word)
    (update : View → HaleMemory.Bytes → HaleMemory.Bytes) : Prop where
  projection : Projects r model
  bytes : ∀ v m, Fits s v → r.run (view v) (codec v) (memory m) =
    some (eval (inputs s (view v) (memory m)) value, memory (update v m))

theorem checked {r : Routine s} {model : Semantics} {value : Expr s.reads.length .word}
    {update : View → HaleMemory.Bytes → HaleMemory.Bytes} (eq : Projects r model)
    (bytes : ∀ v m, Fits s v → model (view v) (codec v) (memory m) =
      some (eval (inputs s (view v) (memory m)) value, memory (update v m))) :
    Checked r model value update :=
  ⟨eq, fun v m fits => (eq (view v) (codec v) (memory m) True.intro).trans (bytes v m fits)⟩

end HaleIR.Buffer.Source
