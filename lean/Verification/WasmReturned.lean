/- The command's equations quantify over constructor families. Hold a
   named call to the argument image in its incoming heap and to the
   returned image in its outgoing heap, before a second consumer can
   discard any fields. -/
namespace HaleWasm.Heap
open Trace (Storage)
open HaleWord (W)

private def slot (s : Storage) (child : Image → Nat → Bool) (p : Nat) : Image → Bool
  | .word x => getField s p 8 == some x.toNat
  | .ref x => (getField s p 4).any (child x)
  | _ => false

def located (s : Storage) : Nat → Image → Nat → Bool
  | fuel+1, .node tag fields, p =>
    (getField s p 4).any fun q =>
      getField s q 4 == some tag && (List.finRange fields.length).all fun j =>
        slot s (located s fuel) (q+4+8*j.val) (fields.get j)
  | _,_,_ => false

theorem located_stored {s : Storage} {fuel p : Nat} {x : Image} (ok : located s fuel x p) :
    Stored s 0 s.next fuel x p := by
  induction fuel generalizing p x with
  | zero => cases x <;> contradiction
  | succ fuel ih =>
    cases x with
    | word | ref => contradiction
    | node tag fields =>
      cases wr : getField s p 4 with
      | none => simp [located,wr] at ok
      | some q =>
        simp only [located,wr,Option.any_some,Bool.and_eq_true,beq_iff_eq,List.all_eq_true] at ok
        refine .node (field_of_read wr) (field_of_read ok.1) ?_
        intro j y hy
        have hj := (List.getElem?_eq_some_iff.mp hy)
        obtain ⟨bound,rfl⟩ := hj
        have got := ok.2 ⟨j,bound⟩ (by simp)
        change slot s (located s fuel) (q+4+8*j) fields[j] = true at got
        generalize fields[j] = value at got ⊢
        cases value with
        | word v => exact .word (field_of_read (by simpa [slot] using got))
        | ref v =>
          cases rd : getField s (q+4+8*j) 4 with
          | none => simp [slot,rd] at got
          | some a =>
            exact .ref (field_of_read rd) (ih (by simpa [slot,rd] using got))
        | node => contradiction

private def holds (s : Storage) (ty : Nat) (v : W) : Image → Bool
  | .word x => ty == 126 && v == x
  | .node tag xs => ty == 127 && v.toNat < 2^32 && located s 64 (.node tag xs) v.toNat
  | _ => false

-- Wasm fixes the exact arity and the i32/i64 type at every position.
-- Only invariant source words can be absent in an optimized signature.
private def arguments (s : Storage) : List (Bool × Image) → List (Nat × W) → Bool
  | [], actual => actual.isEmpty
  | (fixed,x)::xs, actual =>
    (actual.head?.any (fun (ty,v) => holds s ty v x) && arguments s xs actual.tail) ||
    (fixed && arguments s xs actual)

def answers (c : Trace.Invocation) (inputs : List (Bool × Image)) (output : Image) : Bool :=
  match c.args with
  | (127,arena) :: xs =>
    2^32 ≤ arena.toNat && arena.toNat < 2^33 && c.before.live.contains (arena.toNat-2^32) &&
    arguments c.before inputs xs && holds c.after c.resultType c.result output
  | _ => false

-- Runtime calls have their own contracts. Every other helper runs to
-- completion, including compiler-generated copies with no source name.
def indices (b : Bytes) (names : List (List Nat)) : List Nat :=
  names.filterMap (privateIndex b)

def returned (ids : List Nat) (report : Option Report) : Option HaleCommand.Result := do
  let r ← report
  guard (r.calls.any fun m => match m with
    | .call c => ids.contains c.target
    | _ => false)
  guard (r.calls.all fun m => match m with | .passed => false | _ => true)
  return r.output

end HaleWasm.Heap
