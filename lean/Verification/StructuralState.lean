namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

-- Specialize only a known control word. Every remaining register and
-- input word is arbitrary, including all words carried to the next call.
def stage (b : Bytes) (e : Entry) (tag : Nat) (phase : W) (arity : Nat) : Plan :=
  let regs := (List.range arity).map fun j => Term.arg (j+1)
  let args := regs.take e.forwarded ++ [.lit phase.toNat] ++ regs.drop e.forwarded
  (readPlan b e .worker tag args).getD .reject

inductive Action where
  | stop (r : Row)
  | resume (args : List W) (emit : Option Row)
  deriving DecidableEq, Repr

def act (xs : List W) : Plan → Option Action
  | .fork t y n =>
    if t.holds 128 (fun _ => 8) (environment xs) then act xs y else act xs n
  | .srem i v k next =>
    if xs.length = i then
      let value := Term.eval 128 (fun _ => 8) (environment xs) v
      act (xs ++ [value.srem (BitVec.ofNat 64 k)]) next
    else none
  | .urem i v k next =>
    if xs.length = i ∧ 0 < k ∧ k < 2^64 then
      let value := Term.eval 128 (fun _ => 8) (environment xs) v
      act (xs ++ [value.umod (BitVec.ofNat 64 k)]) next
    else none
  | .shl i v n next =>
    if xs.length = i then
      let eval := Term.eval 128 (fun _ => 8) (environment xs)
      act (xs ++ [eval v <<< ((eval n).toNat % 64)]) next
    else none
  | .resume args emit =>
    let eval := Term.eval 128 (fun _ => 8) (environment xs)
    some (.resume (args.map eval) (emit.map fun (j,fs) => ⟨j,fs.map (Option.map eval)⟩))
  | p => (p.eval xs).map Action.stop

-- With no fixed argument, all forwarded words stay symbolic. The
-- constructor field occupies variable zero even for the terminal tag.
def forwardedStage (b : Bytes) (e : Entry) (tag : Nat) : Plan :=
  let regs := (List.range e.forwarded).map fun j => Term.arg (j+1)
  (readPlan b e .worker tag regs).getD .reject

-- The phase follows the leading forwarded words. Variable zero is the
-- constructor's first word (zero when absent), followed by registers.
def advance (b : Bytes) (e : Entry) (r : Row) (args : List W) : Option Action := do
  guard (r.fields.isEmpty || (r.fields.length ≤ 2 && r.fields.head?.join.isSome &&
    (r.fields.length == 1 || r.fields[1]? == some none)))
  if args.length == e.forwarded then
    act ((r.words.headD 0)::args) (forwardedStage b e r.tag)
  else
    let phase ← args[e.forwarded]?
    let regs := args.take e.forwarded ++ args.drop (e.forwarded+1)
    act ((r.words.headD 0)::regs) (stage b e r.tag phase regs.length)

inductive Processes (b : Bytes) (e : Entry) : List W → Image → Image → Prop where
  | stop {args r s x v} :
    Fits e .worker r → advance b e r args = some (.stop s) → s.fields.all Option.isSome →
    Runs b e .copy (s.image (.word 0)) v →
    Processes b e args (r.image x) v
  | skip {args r more x y v} :
    Fits e .worker r → advance b e r args = some (.resume more none) → r.fields.contains none →
    Processes b e more x y → Runs b e .copy y v →
    Processes b e args (r.image x) v
  | emit {args r more s x y v} :
    Fits e .worker r → advance b e r args = some (.resume more (some s)) →
    r.fields.contains none → s.fields.contains none →
    Processes b e more x y → Runs b e .copy (s.image y) v →
    Processes b e args (r.image x) v

-- The direct result is a fresh row without a child. On the other
-- path the exact worker result becomes the tail of the head row,
-- and the final copy must run on the assembled image.
inductive Updates (b : Bytes) (name : List Nat) (worker : Entry) (xs : List W) (input : Image) :
    Image → Prop where
  | prepend {r : Row} {out} :
      xs.length = 1 →
      act xs ((readPrepend b name worker).getD .reject) = some (.resume [] (some r)) →
      r.fields.contains none →
      Runs b worker .copy (r.image input) out →
      Updates b name worker xs input out
  | stop {r : Row} :
      xs.length = worker.forwarded + 1 →
      act xs ((readUpdate b name worker).getD .reject) = some (.stop r) →
      r.fields.all Option.isSome →
      Updates b name worker xs input (r.image (.word 0))
  | copy {r : Row} {ws tail out} :
      xs.length = worker.forwarded + 1 →
      act xs ((readUpdate b name worker).getD .reject) = some (.resume ws (some r)) →
      r.fields.contains none →
      Processes b worker ws input tail →
      Runs b worker .copy (r.image tail) out →
      Updates b name worker xs input out

-- As for Composed, with a checked initialization of the second stage.
def ProcessAfter (b : Bytes) (first second : Entry) (args : List W) (x z : Image) : Prop :=
  ∃ y, Runs b first .worker x y ∧ Processes b second args y z

-- Both calls receive the original arguments. The intermediate image
-- must be the actual result of the first call on those arguments.
def ProcessBoth (b : Bytes) (first second : Entry) (args : List W) (x z : Image) : Prop :=
  ∃ y, Processes b first args x y ∧ Processes b second args y z

-- Disjoint input vectors, with the same intermediate image on both sides.
def ProcessPair (b : Bytes) (first second : Entry) (left right : List W) (x z : Image) : Prop :=
  ∃ y, Processes b first left x y ∧ Processes b second right y z

-- A Wasm stage table only needs the values proposed for the decoded
-- module. Normalize its closed data without constructing a reduction
-- proof. The emitted theorem must still prove the entire equation
-- against the original terms by kernel decision.
open Lean Meta Elab Term in
scoped elab "wasmStageEq " t:term : term => do
  let input ← elabTermEnsuringType t (mkApp (mkConst ``List [.zero]) (← mkFreshExprMVar (mkSort .one)))
  synthesizeSyntheticMVarsNoPostponing
  let input ← instantiateMVars input
  let rhs ← withTransparency .all (Lean.Meta.reduce input)
  if input == rhs then throwError "cannot reduce stages"
  mkEq input rhs

-- Move a low mask from the right of an equality to the low field
-- without changing the high field. No value restriction on either word.
theorem lowEq (k : W) (n : Nat) (hk : k.toNat < 2^n) (x y : W) :
    ((x &&& k) ||| (y <<< n)) = k ↔
    (((x ^^^ 18446744073709551615#64) &&& k) ||| (y <<< n)) = 0#64 := by
  rw [← BitVec.xor_eq_zero_iff]
  suffices ((x &&& k) ||| (y <<< n)) ^^^ k =
      ((x ^^^ 18446744073709551615#64) &&& k) ||| (y <<< n) by rw [this]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  by_cases h : n ≤ i
  · have no : k.getLsbD i = false := Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le hk (Nat.pow_le_pow_right (by decide) h))
    simp [no]
  · have ones : (18446744073709551615#64).getLsbD i = true := by
      change (BitVec.allOnes 64).getLsbD i = true
      rw [BitVec.getLsbD_allOnes, decide_eq_true hi]
    simp [BitVec.getLsbD_shiftLeft,Nat.lt_of_not_ge h,ones]
    cases x.getLsbD i <;> cases k.getLsbD i <;> rfl

theorem xorSwap (x y z : BitVec 64) : x ^^^ (y ^^^ z) = y ^^^ (x ^^^ z) := by
  rw [← BitVec.xor_assoc, BitVec.xor_comm x y, BitVec.xor_assoc]

theorem shiftMask (power high low : W) (n : Nat)
    (hp : power = BitVec.twoPow 64 n) (hh : high = low <<< n) (x : W) :
    (x * power) &&& high = (x &&& low) <<< n := by
  rw [hp,hh,← BitVec.shiftLeft_eq_mul_twoPow]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp [BitVec.getLsbD_shiftLeft]
  grind
theorem moveXor (x y k : W) : ((x ^^^ k) ^^^ y) = 0#64 ↔ y ^^^ x = k := by
  rw [BitVec.xor_eq_zero_iff, ← BitVec.xor_left_inj x (y := k), BitVec.xor_assoc, BitVec.xor_self]
  simp [BitVec.xor_comm,eq_comm]

-- A signed comparison of a word with the top bit flipped is an
-- unsigned comparison in a shifted interval.
theorem bias (x : W) :
    (x ^^^ 9223372036854775808#64).toInt = (x.toNat : Int) - 9223372036854775808 := by
  have low : (x ^^^ 9223372036854775808#64).toNat % 2^63 = x.toNat % 2^63 := by
    rw [BitVec.toNat_xor,Nat.xor_mod_two_pow,show (9223372036854775808#64).toNat % 2^63 = 0 from rfl,Nat.xor_zero]
  have high : (x ^^^ 9223372036854775808#64).msb = !x.msb := by
    rw [BitVec.msb_xor,show (9223372036854775808#64).msb = true from rfl]
    cases x.msb <;> rfl
  simp only [BitVec.msb_eq_decide] at high
  have h := x.isLt
  have g := (x ^^^ 9223372036854775808#64).isLt
  rw [BitVec.toInt_eq_toNat_cond]
  by_cases sign : 2^63 ≤ x.toNat
  · rw [show decide (2^(64-1) ≤ x.toNat) = true from decide_eq_true sign, Bool.not_true] at high
    have h' := of_decide_eq_false high
    split <;> omega
  · rw [show decide (2^(64-1) ≤ x.toNat) = false from decide_eq_false sign, Bool.not_false] at high
    have h' := of_decide_eq_true high
    split <;> omega

theorem joinLow (x y : W) (power low : W) (n : Nat)
    (hp : power = BitVec.twoPow 64 n) (hl : low.toNat < 2^n) :
    (x &&& low) ^^^ (y <<< n) = (x &&& low) ||| (y * power) := by
  rw [hp, ← BitVec.shiftLeft_eq_mul_twoPow]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  by_cases h : n ≤ i
  · have no : low.getLsbD i = false := Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le hl (Nat.pow_le_pow_right (by decide) h))
    simp [no]
  · simp [BitVec.getLsbD_shiftLeft,Nat.lt_of_not_ge h]


-- Bit selection can discard bits known to be clear on a taken branch.
theorem reduceMask (mask value full rest : W)
    {x : W} (test : x &&& mask = value)
    (clear : rest = full &&& (~~~mask ||| value)) : x &&& rest = x &&& full := by
  rw [clear,← test]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp [hi]
  cases full[i] <;> cases mask[i] <;> cases x[i] <;> rfl

theorem maskedDifference (x y k : W) :
    (x ^^^ y) &&& k = (x &&& k) ^^^ (y &&& k) := by
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp [hi]
  cases x[i] <;> cases y[i] <;> cases k[i] <;> rfl

theorem maskedEqual (x y k : W) :
    (x &&& k) ^^^ (y &&& k) = k ↔ (x &&& k) = (y &&& k) ^^^ k := by
  rw [← BitVec.xor_left_inj (y &&& k) (y := (y &&& k) ^^^ k),BitVec.xor_comm (y &&& k) k,
    BitVec.xor_assoc k (y &&& k),BitVec.xor_self]
  simp

theorem addLow (k power : W) (n : Nat)
    (hp : power.toNat = 2^n) (hl : k.toNat < 2^n) (x y : W) :
    y * power + (x &&& k) = (x &&& k) ||| (y * power) := by
  have lt : (x &&& k).toNat < 2^n := by
    rw [BitVec.toNat_and]
    exact Nat.lt_of_le_of_lt Nat.and_le_right hl
  apply BitVec.eq_of_toNat_eq
  rw [BitVec.toNat_add,BitVec.toNat_or,BitVec.toNat_mul,hp,Nat.mul_comm y.toNat,
    Nat.mod_add_mod,Nat.two_pow_add_eq_or_of_lt lt,Nat.or_mod_two_pow,
    Nat.mod_eq_of_lt (x &&& k).isLt,Nat.or_comm]

theorem disjointAdd (x y k power : W)
    (hp : power.toNat = 2^power.toNat.log2) (hl : k.toNat < 2^power.toNat.log2) :
    (x &&& k) ||| (y * power) = y * power + (x &&& k) :=
  (addLow k power _ hp hl x y).symm

-- Keep a masked, shifted field canonical even when the compiler has
-- already cleared the low mask bits. The second premise makes this
-- a terminating simp rule on constant masks.
theorem clearShiftedMask (x power mask : W)
    (hp : power = BitVec.twoPow 64 power.toNat.log2)
    (_hm : mask ≠ (mask >>> power.toNat.log2) <<< power.toNat.log2) :
    (x * power) &&& mask = (x * power) &&& ((mask >>> power.toNat.log2) <<< power.toNat.log2) := by
  have shifted : x * power = x <<< power.toNat.log2 := by
    rw [BitVec.shiftLeft_eq_mul_twoPow, ← hp]
  rw [shifted, BitVec.shiftLeft_ushiftRight, BitVec.and_comm mask,
    ← BitVec.and_assoc, ← BitVec.shiftLeft_and_distrib, BitVec.and_allOnes]

theorem liftedMask (x power high : W)
    (hp : power = BitVec.twoPow 64 power.toNat.log2)
    (hh : high = (high >>> power.toNat.log2) <<< power.toNat.log2) :
    (x * power) &&& high = (x &&& (high >>> power.toNat.log2)) <<< power.toNat.log2 :=
  shiftMask power high _ _ hp hh x

-- Reuse the module decode across a finite family of closed stages.
-- Only a kernel decision can turn the proposed plans into evidence.
scoped syntax "checkedStages " term (" => " term)? : term
open Lean Meta Elab Term in
elab_rules : term
  | `(checkedStages $t $[=> $proposed]?) => do
    let input ← elabTermEnsuringType t (mkApp (mkConst ``List [.zero]) (← mkFreshExprMVar (mkSort .one)))
    synthesizeSyntheticMVarsNoPostponing
    let input ← instantiateMVars input
    let checkPlan := fun rhs => do
      let goal ← mkEq input rhs
      let proof ← mkDecideProof goal
      let name ← withOptions (Elab.async.set · false) <| mkAuxLemma [] goal proof
      return mkConst name
    if let some p := proposed then
      let plan ← elabTermEnsuringType p (← inferType input)
      synthesizeSyntheticMVarsNoPostponing
      let plan ← instantiateMVars plan
      -- An equivalent implementation may have a different symbolic plan.
      -- Roll back a failed proposal and derive the actual plan as before.
      if let some proof ← observing? (checkPlan plan) then
        return proof
    let .step rhs _ _ _ ← Lean.Meta.Tactic.Cbv.cbvEntry input | throwError "cannot reduce stages"
    checkPlan rhs

-- Use reduction only to propose a closed plan. Recheck its equality
-- with the decoded body by kernel decision, keeping the intermediate
-- reduction proof out of the independently replayed dependency graph.
open Lean Meta Elab Tactic Conv in
scoped elab "checkedPlan" : conv => withMainContext do
  let lhs ← getLhs
  let .step rhs _ _ _ ← Lean.Meta.Tactic.Cbv.cbvEntry lhs | return
  let goal ← mkEq lhs rhs
  let proof ← mkDecideProof goal
  let name ← withOptions (Elab.async.set · false) <| mkAuxLemma [] goal proof
  updateLhs rhs (mkConst name)

end HaleWasm.Heap.Spine
