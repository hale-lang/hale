/- A worker may inline a chain of pushes around its recursive call.
   Read the empty row by the ordinary map reader. On a cell there is
   no terminal helper. Each intermediate copy must take the most
   recent live result, including the final copy back to the parent. -/
namespace HaleWasm.Heap.Spine

def readUnroll (b : Bytes) (e : Entry) (tag : Nat) : WriterPlan :=
  match group b e [] none, e.input[tag]? with
  | some g, some [false,true] =>
    -- The terminal helper arm is impossible on a nonempty row.
    -- Use the checked, distinct copy index as a forbidden target.
    match g.code.copy with
    | some forbidden => writerWalk g forbidden (.fold tag [false,true]) 1 g.tree
        { frame := { args := [.arena,.wrapper], child := true } }
    | none => .reject
  | _, _ => .reject

inductive Unrolls (b : Bytes) (e : Entry) : Image → Image → Prop where
  | leaf {tag y} :
      Runs b e .worker (.node tag []) y →
      Unrolls b e (.node tag []) y
  | next {tag w xs x ops y} :
      Fits e .worker ⟨tag,[some w,none]⟩ →
      (readUnroll b e tag).eval [w] = some (.recur [] ops) →
      Unrolls b e xs x → Builds b e [] ops x y →
      Unrolls b e (.node tag [.word w,.ref xs]) y

end HaleWasm.Heap.Spine
