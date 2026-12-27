/- A tag-only delivery worker either constructs a fresh nullary error
   or keeps the complete second image. The final deep copy always runs,
   even when the retained image is already a failure prefix. -/
namespace HaleWasm.Heap.Spine
open HaleTrace hiding W

inductive DeliveryChoice where
  | keep
  | terminal (tag : Nat)
  deriving DecidableEq, Repr

def DeliveryChoice.select (input : Image) : DeliveryChoice → Image
  | .keep => input
  | .terminal k => .node k []

-- Delivery starts with a held argument and cannot read a child.
-- Selection starts without that argument. Only the nominated child
-- load can supply the held value for the copy.
private def deliveryEvent (c : Code) (tag : Nat) (slot : Option Nat)
    (s : Frame) (choice : Option DeliveryChoice)
    (event : Event) : Option (Frame × Option DeliveryChoice) := do
  if let .call f args [] := event then
    if c.copy == some f.toNat && f ≥ 0 then
      guard choice.isNone
      let [x,a] := args | none
      let some .arena := s.get a | none
      let v ← s.get x
      let route ← match v with
        | .held => do
          guard s.writes.isEmpty
          pure DeliveryChoice.keep
        | .block .. => do
          let .done k [] ← finish c.output s v | none
          pure (.terminal k)
        | _ => none
      return ({s with sites := s.sites ++ [some .copied], writes := []}, some route)
    let some role := c.roles.lookup f | none
    if choice.isSome then
      let .release := role | none
  else
    guard choice.isNone
    if let some j := slot then
      if let .load a k := event then
        if let (.payload,d) ← address s a then
          if d != 0 then
            guard (k == 4 && d == 4 + 8*j)
            return ({s with sites := s.sites ++ [some .held]}, none)
  let (cell,t) ← step c tag [] s event
  return ({t with sites := t.sites ++ [cell]}, choice)

private def deliveryPath (c : Code) (tag : Nat) (slot : Option Nat) :
    Tree → Frame → Option DeliveryChoice → Option DeliveryChoice
  | .step ev rest, s, selected => do
    let (next,r) ← deliveryEvent c tag slot s selected ev
    deliveryPath c tag slot rest next r
  | .branch b y n, s, selected => do
    let t ← test s b
    guard (fixed t.a && fixed t.b)
    if t.holds 128 (fun _ => 8) (environment []) then deliveryPath c tag slot y s selected
    else deliveryPath c tag slot n s selected
  | .ret v, s, selected => do
    guard (!s.live && s.writes.isEmpty)
    let some .copied := s.get v | none
    selected
  | _,_,_ => none

private def readDispatch (b : Bytes) (w : Entry) (name : List Nat) (tag : Nat)
    (args : List Cell) (slot : Option Nat) :
    Option DeliveryChoice := do
  let m ← openModule b
  let f ← privateIndex b name
  let g ← privateIndex b w.copier
  let roles ← Trace.roles b
  guard (f != g && (roles.lookup (f : Int)).isNone && (roles.lookup (g : Int)).isNone)
  let _ ← entryBody m f ([96,args.length] ++ List.replicate args.length 127 ++ [1,127])
  let _ ← entryBody m g [96,2,127,127,1,127]
  let create := roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b f [0] create
  deliveryPath ⟨f,some g,roles,w.output⟩ tag slot tree {args} none

def readDelivery (b : Bytes) (w : Entry) (name : List Nat) (tag : Nat) :
    Option DeliveryChoice :=
  readDispatch b w name tag [.arena,.wrapper,.held] none

inductive Delivers (b : Bytes) (w : Entry) (name : List Nat) : Image → Image → Image → Prop where
  | run {tag fields x y} (route : DeliveryChoice) :
      readDelivery b w name tag = some route →
      Runs b w .copy (route.select x) y →
      Delivers b w name (.node tag fields) x y

def readSelection (b : Bytes) (w : Entry) (tag : Nat) (slot : Option Nat) :
    Option DeliveryChoice := do
  let fields ← w.input[tag]?
  if let some j := slot then
    guard (fields[j]? == some true)
  readDispatch b w w.name tag [.arena,.wrapper] slot

-- The selected image is the exact field of this header, including
-- its entire suffix. A terminal is built and copied independently.
inductive Selects (b : Bytes) (w : Entry) : Image → Image → Prop where
  | terminal {tag fields k y} :
      readSelection b w tag none = some (.terminal k) →
      Runs b w .copy (.node k []) y →
      Selects b w (.node tag fields) y
  | field {tag} {fields : List Image} {x y} (j : Nat) :
      fields[j]? = some (.ref x) →
      readSelection b w tag (some j) = some .keep →
      Runs b w .copy x y →
      Selects b w (.node tag fields) y

end HaleWasm.Heap.Spine
