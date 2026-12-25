namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

-- Specialize only a known control word. Every remaining register and
-- input word is arbitrary, including all words carried to the next call.
def stage (b : Bytes) (e : Entry) (tag : Nat) (phase : W) (arity : Nat) : Plan :=
  let args := .lit phase.toNat :: (List.range arity).map fun j => Term.arg (j+1)
  (readPlan b e .worker tag args).getD .reject

inductive Action where
  | stop (r : Row)
  | resume (args : List W) (emit : Option Row)
  deriving DecidableEq, Repr

def act (xs : List W) : Plan → Option Action
  | .fork t y n =>
    if t.holds 128 (fun _ => 8) (environment xs) then act xs y else act xs n
  | .resume args emit =>
    let eval := Term.eval 128 (fun _ => 8) (environment xs)
    some (.resume (args.map eval) (emit.map fun (j,fs) => ⟨j,fs.map (Option.map eval)⟩))
  | p => (p.eval xs).map Action.stop

-- The phase is the leading word argument. Variable zero is the
-- constructor's first word (zero when absent), followed by registers.
def advance (b : Bytes) (e : Entry) (r : Row) (args : List W) : Option Action := do
  let phase :: regs := args | none
  guard (r.fields.isEmpty || (r.fields.length ≤ 2 && r.fields.head?.join.isSome &&
    (r.fields.length == 1 || r.fields[1]? == some none)))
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

end HaleWasm.Heap.Spine
