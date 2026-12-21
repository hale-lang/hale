/- Whole histories of one serialized method on a live byte heap.
   Each invocation reads the heap returned by its predecessor. -/
namespace HaleHistory
open HaleWord HaleMemory

def execute (bits off : Nat) (code : Update) (s : Receiver) :
    List Call → Option (List W × Receiver)
  | [] => some (s.words [off],s)
  | x::xs => do
    let t ← s.call bits [off] 1 code [x.arg]
    let (trace,last) ← execute bits off code t xs
    return (s.words [off] ++ trace,last)

def realizes (bits off : Nat) (code : Update) (spec : W → W → W) :=
  ∀ (xs : List Call) (s : Receiver) (v : W), ordered xs →
    s.ready bits [off] → s.words [off] = [v] →
    realTime xs ∧ ∃ last, execute bits off code s xs = some (states spec v xs,last) ∧
      last.ready bits [off] ∧ ∀ b, apart s.base [off] b →
        readLE last.memory b.start b.size = readLE s.memory b.start b.size

theorem byStorage {bits off : Nat} {code : Update} {change spec : W → W → W}
    (step_eq : ∀ x y, step code [x,y] = some [change x y])
    (law : linearizable change spec) : realizes bits off code spec := by
  intro xs s v order ready words
  obtain ⟨time,same⟩ := law xs v order
  refine ⟨time,?_⟩
  rw [← same]
  clear time same order
  induction xs generalizing s v with
  | nil => exact ⟨s,by simp [execute,states,words],ready,fun _ _ => rfl⟩
  | cons a xs ih =>
    let vs := [change v a.arg]
    have next : s.call bits [off] 1 code [a.arg] = some (s.put [off] vs) := by
      refine Receiver.commit ready rfl ?_ rfl
      rw [words]
      exact step_eq v a.arg
    have frame : s.preserves (s.put [off] vs) bits [off] vs :=
      Receiver.frame ready (by simp [distinct]) rfl
    obtain ⟨last,trace,live,rest⟩ :=
      ih (s.put [off] vs) (change v a.arg) frame.1 frame.2.1
    refine ⟨last,?_,live,fun b h => (rest b h).trans (frame.2.2.1 b h).1⟩
    simp [execute,next,trace,words,states]

end HaleHistory
