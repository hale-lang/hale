namespace HaleWasm
open HaleWord
open HaleTrace (Term Tree)

-- The argument in position zero is the parent arena. The other
-- parameters have the same order as the inputs of the word machine.
private def term : Expr → Option Term
  | .input i => some (.arg (i+1))
  | .lit x => some (.lit x.toNat)
  | .add a b => do return .add (← term a) (← term b)
  | .sub a b => do return .sub (← term a) (← term b)
  | .mul a b => do return .mul (← term a) (← term b)
  -- wordOp already reduced the i64 shift count modulo 64. Keep
  -- its wrapping product in the arithmetic event language.
  | .shl a k => do return .mul (← term a) (.lit (2^k))
  | .pick op a b x y => do
    let u ← term a
    let v ← term b
    let yes ← term x
    let no ← term y
    return match op with
      | .eq => .pick 8 .eq u v yes no
      | .ne => .pick 8 .eq u v no yes
      | .lt => .pick 8 .lt u v yes no
      | .le => .pick 8 .le u v yes no
      | .gt => .pick 8 .lt v u yes no
      | .ge => .pick 8 .le v u yes no
  | _ => none

-- A child is introduced by the unique transition from ready to
-- live. Calls to ordinary helpers do not consume event numbers.
private def events (value : Term) : List (Nat × Slot) → Option Tree
  | [] => some (.ret value)
  | (f,a) :: rest => do
    let arg ← match a with
      | .parent => some (Term.arg 0)
      | .child => some (Term.result 0)
      | _ => none
    return .step (.call f [arg] []) (← events value rest)

structure RegionRun where
  entry : Option Entry
  create : Int
  release : Int
  tree : Tree

def scratch (b : Bytes) (createName releaseName name : List Nat) (arity : Nat) : RegionRun :=
  let result : Option RegionRun := do
    let create ← privateIndex b createName
    let release ← privateIndex b releaseName
    let (entry,log) ← regionRun b createName releaseName name arity
    return ⟨some entry,create,release,← events (← term entry.value) log⟩
  result.getD ⟨none,-1,-1,.stuck 0⟩

end HaleWasm
