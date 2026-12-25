namespace HaleWasm.Heap.Spine
open HaleWord (W)

structure ScalarQuery where
  name : List Nat
  arity : Nat

def queryPlan (b : Bytes) (first : Entry) (q : ScalarQuery) (tag : Nat) : Plan :=
  (readScalar b q.name first.output q.arity tag).getD .reject

-- The query walks a live immutable value. No fresh record is returned.
-- Each call passes its entire vector of words to the one recursive child.
inductive ReadsWords (b : Bytes) (first : Entry) (q : ScalarQuery) : Image → List W → W → Prop where
  | stop {r : Row} {x w} {ws : List W} :
    first.output[r.tag]? = some (r.fields.map Option.isNone) →
    ws.length = q.arity → (r.fields = [] ∨ r.fields.map Option.isNone = [false,true]) →
    act (r.words.headD 0 :: ws) (queryPlan b first q r.tag) = some (.stop ⟨0,[some w]⟩) →
    ReadsWords b first q (r.image x) ws w
  | next {r : Row} {x w} {ws more : List W} :
    first.output[r.tag]? = some (r.fields.map Option.isNone) →
    ws.length = q.arity → r.fields.map Option.isNone = [false,true] →
    act (r.words.headD 0 :: ws) (queryPlan b first q r.tag) = some (.resume more none) →
    more.length = ws.length →
    ReadsWords b first q x more w →
    ReadsWords b first q (r.image x) ws w

def ReadAfter (b : Bytes) (first : Entry) (q : ScalarQuery)
    (args ws : List W) (x : Image) (z : W) : Prop :=
  ∃ y, Processes b first args x y ∧ ReadsWords b first q y ws z

end HaleWasm.Heap.Spine
