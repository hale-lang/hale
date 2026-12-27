/- The initialized head of a preparation worker either returns a
   copied terminal or calls itself on the child. A recursive request
   establishes no result or continuation for that branch. -/
namespace HaleWasm.Heap.Spine.Preparation
open HaleTrace hiding W
open HaleWord (W)

-- The first wrapper is built locally. Its payload load, then its tag
-- load, precede the stores of a distinct wrapper and payload.
private inductive Local where
  | building
  | payload (first : Built)
  | tagged (first : Built)

private def event (c : Code) (tag : Nat) (fs : List Bool) (s : Frame)
    (localCopy : Local) (ev : Event) : Option (Frame × Local) := do
  if let .load a k := ev then
    match ← address s a with
    | (v@(.block ..),0) =>
      let .building := localCopy | none
      guard (k == 4 && s.writes.length == 2)
      let first ← inspect c.output s v
      guard first.fields.isEmpty
      return ({s with sites := s.sites ++ [some .held]}, .payload first)
    | (.held,0) =>
      let .payload first := localCopy | none
      guard (k == 4)
      return ({s with sites := s.sites ++ [some (.scalar (.lit first.tag))]}, .tagged first)
    | _ => pure ()
  let (v,t) ← step c tag fs s ev
  return ({t with sites := t.sites ++ [v]},localCopy)

private def walk (c : Code) (tag : Nat) (fs : List Bool) : Tree → Frame → Local → Plan
  | .ret v,s,.tagged first =>
    (do
      guard (!s.live && s.writes.length == 4)
      let last ← inspect c.output s (← s.get v)
      guard (last.tag == first.tag && last.fields.isEmpty &&
        last.wrapper != first.wrapper && last.wrapper != first.payload &&
        last.payload != first.wrapper && last.payload != first.payload)
      pure (Plan.done last.tag [])).getD .reject
  | .step ev t,s,l =>
    let next := match event c tag fs s l ev with
      | none => Plan.reject
      | some (state,r) => walk c tag fs t state r
    if let .call f args [] := ev then
      if f == c.self then
        -- Stop exactly at the call. Do not model a return as an
        -- already established image of a recursive result.
        match l, descend s args with
        | .building, some (_,next) =>
          if s.writes.isEmpty then .resume next.arguments none else .reject
        | _,_ => .reject
      else next
    else next
  | .branch b y n,s,l =>
    match test s b with
    | none => .reject
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment []) then walk c tag fs y s l
        else walk c tag fs n s l
      else .fork t (walk c tag fs y s l) (walk c tag fs n s l)
  | _,_,_ => .reject

-- The producer consumes the selector's output family and returns
-- the selector's input family. Keep both i64 operands in ABI order.
private def inspectHead (b : Bytes) (w : Entry) (name : List Nat) (p q : W) (tag : Nat) : Option Plan := do
  let m ← openModule b
  let f ← privateIndex b name
  let roles ← Trace.roles b
  guard (roles.lookup (f : Int)).isNone
  let _ ← entryBody m f [96,4,127,127,126,126,1,127]
  let create := roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b f [0] create
  let fs ← w.output[tag]?
  guard (fs.count true ≤ 1)
  pure (walk ⟨f,none,roles,w.input⟩ tag fs tree
    {args := [.arena,.wrapper,.scalar (.lit p.toNat),.scalar (.lit q.toNat)]} .building)

def read (b : Bytes) (w : Entry) (name : List Nat) (p q : W) (tag : Nat) : Plan :=
  (inspectHead b w name p q tag).getD .reject

open HaleIR.Structural in
inductive First {I O : Type} {Req : Type → Type} (b : Bytes) (w : Entry)
    (name : List Nat) (input : I → Image) (output : O → Image)
    (body : Bodies Req) (request : I → W → W → Req O) (value : I → W → W → O)
    (p q : W) (x : I) : Prop where
  | returned (r : Row) (child : Image) (k : Nat) :
      Fits w .copy r → input x = r.image child →
      act r.words (read b w name p q r.tag) = some (.stop ⟨k,[]⟩) →
      output (value x p q) = .node k [] →
      First b w name input output body request value p q x
  | requested (r : Row) (tail : I) (a d : W) :
      Fits w .copy r → input x = r.image (input tail) → r.fields.contains none →
      act r.words (read b w name p q r.tag) = some (.resume [a,d] none) →
      Makes body (.call (request x p q)) ⟨_,request tail a d⟩ →
      value x p q = value tail a d →
      First b w name input output body request value p q x

-- LLVM can drop bits known to be zero on the taken branch.
theorem guardedMask {x m k : W} (h : x &&& m = k) {a d : W}
    (covered : m &&& (a ^^^ d) = a ^^^ d) (off : k &&& (a ^^^ d) = 0#64) :
    x &&& a = x &&& d := by
  have he : x &&& (a ^^^ d) = 0#64 := by
    rw [← covered, ← BitVec.and_assoc, h, off]
  apply BitVec.eq_of_getLsbD_eq
  intro i _
  have bit := congrArg (fun y => y.getLsbD i) he
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_xor, BitVec.getLsbD_zero] at *
  cases hx : x.getLsbD i <;> cases ha : a.getLsbD i <;> cases hd : d.getLsbD i <;>
    simp_all

end HaleWasm.Heap.Spine.Preparation
