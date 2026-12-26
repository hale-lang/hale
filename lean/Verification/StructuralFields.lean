/- Check all payload positions of a recursive image, keeping the
   child link separate. The linked plan and the typed source terms
   both use the existing 64-bit circuit comparison. -/
namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)
namespace Fields
open HaleIR
private abbrev Field (n : Nat) := Expr n .word

-- In addition to shifts, LLVM can duplicate a masked field by
-- multiplying it by the sum of one and a power of two. This is only
-- a pair of disjoint copies when the input fits below the shift.
private def product {n : Nat} (k : W) (x : Field n) :
    Option { y : Field n // ∀ ρ, eval ρ x * k = eval ρ y } :=
  let p := k.toNat.log2
  let a := BitVec.twoPow 64 p
  if h : p < 64 ∧ k = a then
    some ⟨.shl x ⟨p,h.1⟩,fun ρ => by
      simp only [eval, BitVec.shiftLeft_eq_mul_twoPow, h.2, a]⟩
  else
    match x with
    | .band z (.lit mask) =>
      if h : p < 64 ∧ k = a + 1#64 ∧ a.toNat = 2^p ∧ mask.toNat < 2^p then
        let low : Field n := .band z (.lit mask)
        some ⟨.bor low (.shl low ⟨p,h.1⟩),fun ρ => by
          simp only [low, eval, h.2.1, BitVec.mul_add, BitVec.mul_one,
            BitVec.shiftLeft_eq_mul_twoPow]
          exact addLow mask a p h.2.2.1 h.2.2.2 _ _⟩
      else none
    | _ => none

private def inputs (n : Nat) (xs : List W) : Inputs n := fun i => xs[i.val]?.getD 0

private abbrev Route (n : Nat) (t : Term) :=
  { e : Field n // ∀ xs, t.eval 128 (fun _ => 8) (environment xs) = eval (inputs n xs) e }

private def route (n : Nat) : (t : Term) → Option (Route n t)
  | .arg j => if h : j < n then some ⟨.arg ⟨j,h⟩, fun _ => rfl⟩ else none
  | .lit k => some ⟨.lit (BitVec.ofNat 64 k), fun _ => rfl⟩
  | .band a b => do
    let x ← route n a
    let y ← route n b
    return ⟨.band x.val y.val,fun xs => by rw [Term.eval,eval,x.property xs,y.property xs]⟩
  | .bor a b => do
    let x ← route n a
    let y ← route n b
    return ⟨.bor x.val y.val,fun xs => by rw [Term.eval,eval,x.property xs,y.property xs]⟩
  | .bxor a b => do
    let x ← route n a
    let y ← route n b
    return ⟨.bxor x.val y.val,fun xs => by rw [Term.eval,eval,x.property xs,y.property xs]⟩
  | .shl t k => do
    if h : k < 64 then
      let x ← route n t
      return ⟨.shl x.val ⟨k,h⟩,fun xs => by rw [Term.eval,eval,x.property xs]⟩
    else none
  | .shr t k => do
    if h : k < 64 then
      let x ← route n t
      return ⟨.shr x.val ⟨k,h⟩,fun xs => by rw [Term.eval,eval,x.property xs]⟩
    else none
  | .mul t (.lit k) => do
    let x ← route n t
    let y ← product (BitVec.ofNat 64 k) x.val
    return ⟨y.val,fun xs => by rw [Term.eval,Term.eval,x.property xs]; exact y.property _⟩
  | _ => none

private def matchesField {n : Nat} : Option Term → Option (Field n) → Bool
  | none, none => true
  | some t, some e => (route n t).any fun x => Bits.alike x.val e
  | _, _ => false

private def agree {n : Nat} : List (Option Term) → List (Option (Field n)) → Bool
  | [], [] => true
  | a::as, b::bs => matchesField a b && agree as bs
  | _, _ => false

private theorem agree_sound {n : Nat} (xs : List W) (ts : List (Option Term))
    (es : List (Option (Field n))) (h : agree ts es = true) :
    ts.map (Option.map (Term.eval 128 (fun _ => 8) (environment xs))) =
      es.map (Option.map (fun e => eval (inputs n xs) e)) := by
  induction ts generalizing es with
  | nil => cases es <;> simp_all [agree]
  | cons t ts ih =>
    cases es with
    | nil => cases h
    | cons e es =>
      simp only [agree, Bool.and_eq_true] at h
      rw [List.map_cons,List.map_cons,ih es h.2]
      obtain ⟨ok,_⟩ := h
      cases t <;> cases e <;> try rfl
      all_goals try cases ok
      rename_i t e
      simp only [matchesField] at ok
      cases eq : route n t with
      | none => simp [eq] at ok
      | some x =>
        simp only [eq,Option.any_some] at ok
        simp only [Option.map_some, x.property xs, Bits.alike_sound ok]

def matchesRow (n : Nat) (tag : Nat) (es : List (Option (Field n))) : Plan → Bool
  | .done k ts => (k == tag) && agree ts es
  | _ => false

theorem checked (n tag : Nat) (es : List (Option (Field n))) (xs : List W)
    (p : Plan) (h : matchesRow n tag es p = true) :
    p.eval xs = some ⟨tag,es.map (Option.map (fun e => eval (inputs n xs) e))⟩ := by
  cases p <;> try cases h
  simp only [matchesRow,Bool.and_eq_true,beq_iff_eq] at h
  rw [Plan.eval,h.1,agree_sound xs _ es h.2]
end Fields
end HaleWasm.Heap.Spine
