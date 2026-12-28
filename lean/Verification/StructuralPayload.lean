/- A right fold reads the image returned by its recursive call, constructs
   a row, then copies it on the way back. Check each copy independently of
   the values it copies. A reference is never usable as a word. -/
namespace HaleWasm.Heap.Spine.Payload
open HaleTrace hiding W
open HaleWord (W)

-- Retire the old row and all its operands. Only the indicated wrapper,
-- parent arena and live scratch handles cross into the copier. Give the
-- new row its own word slots, disjoint from the enclosing calculation.
private def restart (s : Frame) (source : Option Nat) : Frame :=
  {args := [.arena], scopes := s.scopes, child := true, sites := s.sites.map fun
    | some .scratch => some .scratch
    | some .result => if source.isNone then some .wrapper else none
    | some (.block i n) =>
      if source == some i then some .wrapper
      else if s.writes.any (fun w => w.1.1 == i) then none else some (.block i n)
    | _ => none}

private def usedCopier (s : Frame) : Bool :=
  s.sites.any fun slot => match slot with | some .held => true | _ => false

private def copied (c : Code) (s : Frame) (tag : Nat) (fs : List Bool) (v : Cell) : Bool :=
  match inspect c.output s v with
  | some r =>
    r.tag == tag && r.fields == slots fs && s.writes.length == fs.length + 2 &&
      match r.link with
      | some .held => usedCopier s
      | none => !usedCopier s
      | _ => false
  | _ => false

-- The only non-runtime call allowed in this copy is the linked copier
-- on the nested child, with its reversed arena position. The caller of
-- this reader must also prove Runs on the exact nested image.
private def copyStep (c : Code) (g tag : Nat) (fs : List Bool) (s : Frame)
    (e : Event) : Option Frame := do
  if let .call f [v,a] [] := e then
    if f == (g : Int) then
      let some .child := s.get v | none
      let some .arena := s.get a | none
      guard (!usedCopier s)
      return {s with sites := s.sites ++ [some .held]}
  let (r,t) ← step c tag fs s e
  return {t with sites := t.sites ++ [r]}

private def copies (c : Code) (g tag : Nat) (fs : List Bool) : Tree → Frame → Bool
  | .ret v,s => !s.live && (s.get v).any (copied c s tag fs)
  | .branch b y n,s =>
    match test s b with
    | none => false
    | some t =>
      if !(fixed t.a && fixed t.b) then false
      else if t.holds 128 (fun _ => 8) (environment []) then copies c g tag fs y s
      else copies c g tag fs n s
  | .step e rest,s =>
    let next := do
      if let .load a _ := e then
        if let (v@(.block p 4),0) ← address s a then
          guard (copied c s tag fs v)
          return ← copyStep c g tag fs (restart s (some p)) e
      copyStep c g tag fs s e
    match next with
    | some t => copies c g tag fs rest t
    | none => false
  | _,_ => false

private def pass (g : Nat) (c : Code) (s : Frame) (tree : Tree) : Plan :=
  if c.output.zipIdx.all fun (fs,k) =>
      fs.count true ≤ 1 && copies c g k fs tree (restart s none)
  then .resume s.arguments none else .reject

-- Keep the live input word and register in slots zero and one. The
-- returned row starts at slot two. Its optional pointer remains opaque.
private def receive (s : Frame) : Frame :=
  {s with args := [.arena,.copied,.scalar (.arg 1)], sites := s.sites.map fun
    | some .result => some .wrapper
    | some .scratch => some .scratch
    | some (.scalar v) => some (.scalar v)
    | _ => none}

private def buildStep (c : Code) (inner : Layout) (g k : Nat) (fs : List Bool)
    (s : Frame) (nested : Option Built) (e : Event) : Option (Frame × Option Built) := do
  if let .load a width := e then
    if let (.payload,d) ← address s a then
      if d != 0 then
        guard (d%8 == 4)
        let v ← if ← fs[d/8]? then do
            guard (width == 4)
            pure Cell.held
          else do
            guard (width == 8)
            pure (Cell.scalar (.arg (2+d/8)))
        return ({s with sites := s.sites ++ [some v]},nested)
  if let .call f [v,a] [] := e then
    if f == (g : Int) then
      guard nested.isNone
      let some .arena := s.get a | none
      let r ← inspect inner s (← s.get v)
      let some .held := r.link | none
      return ({s with sites := s.sites ++ [some .result]}, some r)
  let (r,t) ← step c k fs s e
  return ({t with sites := t.sites ++ [r]},nested)

private def rows (inner : Layout) (s : Frame) (outer : Built)
    (nested : Option Built) : Option Plan := do
  let head := (outer.tag,outer.fields)
  let n := 2 + outer.fields.length
  if outer.link.isNone then
    guard (nested.isNone && s.writes.length == n)
    return .expand [head]
  let tail ← match outer.link, nested with
    | some .result, some child => pure child
    | some v@(.block ..), none => do
      let child ← inspect inner s v
      guard child.link.isNone
      pure child
    | _,_ => none
  guard (s.writes.length == n+2+tail.fields.length &&
    outer.wrapper != tail.wrapper && outer.payload != tail.payload &&
    outer.wrapper != tail.payload && outer.payload != tail.wrapper)
  return .expand [head,(tail.tag,tail.fields)]

-- A narrowed tag can include the explicit wrap at 32 bits.
private def constantTag : Term → Bool
  | .pick _ _ a b t f => fixed a && fixed b && fixed t && fixed f
  | v => fixed v

private def build (c : Code) (inner : Layout) (g k : Nat) (fs : List Bool) :
    Tree → Frame → Option Built → Plan
  | .step e rest,s,nested =>
    let next := match buildStep c inner g k fs s nested e with
      | some (u,h) => build c inner g k fs rest u h
      | none => .reject
    if let .load a _ := e then
      if let some (v@(.block p 4),0) := address s a then
        (do
          let r ← inspect c.output s v
          let shape ← c.output[r.tag]?
          let next ← copyStep c g r.tag shape (restart s (some p)) e
          guard (copies c g r.tag shape rest next)
          rows inner s r nested).getD .reject
      else next
    else next
  | .branch b y n,s,r =>
    match test s b with
    | none => .reject
    | some t =>
      if constantTag t.a && constantTag t.b then
        if t.holds 128 (fun _ => 8) (environment []) then build c inner g k fs y s r
        else build c inner g k fs n s r
      else .fork t (build c inner g k fs y s r) (build c inner g k fs n s r)
  | _,_,_ => .reject

private def resume (inner : Layout) (g k : Nat) (c : Code) (s : Frame) (tree : Tree) : Plan :=
  match c.output[k]? with
  | some fs =>
    if s.arguments == [.arg 1] && s.temporaries == 0 && fs.count true ≤ 1 then
      build c inner g k fs tree (receive s) none
    else .reject
  | none => .reject

def evaluate (xs : List W) : Plan → Option (List Row)
  | .fork t l r =>
    if t.holds 128 (fun _ => 8) (environment xs) then evaluate xs l else evaluate xs r
  | p => expansion xs p

theorem masked (x low : W) (n : Nat) :
    (x &&& low) <<< n = (x * BitVec.twoPow 64 n) &&& (low <<< n) :=
  (shiftMask _ _ _ n rfl rfl x).symm

end HaleWasm.Heap.Spine.Payload
