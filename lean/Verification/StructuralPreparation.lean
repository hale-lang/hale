/- The initialized head of a preparation worker either returns a
   copied terminal or calls itself on the child. A recursive request
   establishes no result or continuation for that branch. -/
namespace HaleWasm.Heap.Spine.Preparation
open HaleTrace hiding W
open HaleWord (W)

-- A terminal can come from this frame or from the child call.
-- Keep the two allocation histories separate. A returned terminal
-- needs a recursive derivation in Returns.copy below.
private inductive Origin where
  | built (first : Built)
  | child (tag : Nat)

private def Origin.tag : Origin → Nat
  | .built first => first.tag
  | .child k => k

private inductive Local where
  | building
  | returned (tag : Nat)
  | payload (first : Origin)
  | tagged (first : Origin)

private def event (c : Code) (tag : Nat) (fs : List Bool) (s : Frame)
    (localCopy : Local) (ev : Event) : Option (Frame × Local) := do
  if let .load a k := ev then
    match ← address s a with
    | (v@(.block ..),0) =>
      let .building := localCopy | none
      guard (k == 4 && s.writes.length == 2)
      let first ← inspect c.output s v
      guard first.fields.isEmpty
      return ({s with sites := s.sites ++ [some .held]}, .payload (.built first))
    | (.result,0) =>
      let .returned k' := localCopy | none
      guard (k == 4 && s.writes.isEmpty)
      return ({s with sites := s.sites ++ [some .held]}, .payload (.child k'))
    | (.held,0) =>
      let .payload first := localCopy | none
      guard (k == 4)
      return ({s with sites := s.sites ++ [some (.scalar (.lit first.tag))]}, .tagged first)
    | _ => pure ()
  let (v,t) ← step c tag fs s ev
  return ({t with sites := t.sites ++ [v]},localCopy)

-- The payload worker consumes the same arena and the input child,
-- with one word in place of the two used by the recursive worker.
private def send (s : Frame) (args : List Term) : Option (Option Cell × Frame) := do
  let [a,x,v] := args | none
  let some .arena := s.get a | none
  let some .child := s.get x | none
  guard (!s.child && s.result.isNone)
  return (some .result,{s with child := true, arguments := [← scalar s v]})

private abbrev Continuation := Code → Frame → Tree → Plan

private def walk (after : Option Continuation) (c : Code) (tag : Nat) (fs : List Bool) (reply : Option Nat)
    (target : Option Int) : Tree → Frame → Local → Plan
  | .ret v,s,.tagged first =>
    (do
      guard (!s.live)
      let last ← inspect c.output s (← s.get v)
      guard (last.tag == first.tag && last.fields.isEmpty)
      match first with
      | .built src =>
        guard (s.writes.length == 4 &&
          last.wrapper != src.wrapper && last.wrapper != src.payload &&
          last.payload != src.wrapper && last.payload != src.payload)
        pure (Plan.done last.tag [])
      | .child k =>
        guard (s.child && s.writes.length == 2)
        pure (Plan.resume s.arguments (some (k,[])))).getD .reject
  | .step ev@(.call (-130) ..) rest,s,l =>
    -- The nonempty row contributes its word and one register.
    -- A temporary never replaces the incoming high field.
    if fs == [false,true] then
      unsignedStep s 2 ev fun u => walk after c tag fs reply target rest u l
    else .reject
  | .step ev@(.call (-134) ..) rest,s,l =>
    if target.isSome && fs == [false,true] then
      shiftStep s 2 ev fun u => walk after c tag fs reply target rest u l
    else .reject
  | .step ev t,s,l =>
    let next := match event c tag fs s l ev with
      | none => Plan.reject
      | some (state,r) => walk after c tag fs reply target t state r
    if let .call f args [] := ev then
      if target.isSome && f == c.self then .reject
      else if f == c.self || target == some f then
        let request := if target.isSome then send s args else descend s args
        match l, request with
        | .building, some (v,state) =>
          if !s.writes.isEmpty then .reject
          else if let some finish := after then
            finish c {state with sites := state.sites ++ [v]} t
          else match reply with
          | none => .resume state.arguments none
          | some k =>
            if c.output[k]? == some [] then
              walk after c tag fs reply target t {state with sites := state.sites ++ [v]} (.returned k)
            else .reject
        | _,_ => .reject
      else next
    else next
  | .branch b y n,s,l =>
    match test s b with
    | none => .reject
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment []) then walk after c tag fs reply target y s l
        else walk after c tag fs reply target n s l
      else .fork t (walk after c tag fs reply target y s l) (walk after c tag fs reply target n s l)
  | _,_,_ => .reject

-- The producer consumes the selector's output family and returns
-- the selector's input family. Keep both i64 operands in ABI order.
private def inspectWorker (b : Bytes) (w : Entry) (name : List Nat) (words : List Term)
    (tag : Nat) (reply : Option Nat) (payload : Option (List Nat) := none)
    (after : Option (Nat → Continuation) := none) : Option Plan := do
  let m ← openModule b
  let f ← privateIndex b name
  let roles ← Trace.roles b
  guard (roles.lookup (f : Int)).isNone
  let _ ← entryBody m f ([96,2+words.length,127,127] ++ words.map (fun _ => 126) ++ [1,127])
  let target ← payload.mapM fun callee => do
    let i ← privateIndex b callee
    guard (f != i && (roles.lookup (i : Int)).isNone)
    let _ ← entryBody m i [96,3,127,127,126,1,127]
    pure (i : Int)
  let create := roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b f [0] create
  let fs ← w.output[tag]?
  guard (fs.count true ≤ 1)
  let cont ← after.mapM fun finish => do
    let g ← privateIndex b w.copier
    guard (g != f && target != some (g : Int) && (roles.lookup (g : Int)).isNone)
    let _ ← entryBody m g [96,2,127,127,1,127]
    pure (finish g)
  pure (walk cont ⟨f,none,roles,w.input⟩ tag fs reply target tree
    {args := [.arena,.wrapper] ++ words.map Cell.scalar} .building)

def read (b : Bytes) (w : Entry) (name : List Nat) (p q : W) (tag : Nat) : Plan :=
  (inspectWorker b w name [.lit p.toNat,.lit q.toNat] tag none).getD .reject

def continued (b : Bytes) (w : Entry) (name : List Nat) (p q : W) (tag k : Nat) : Plan :=
  (inspectWorker b w name [.lit p.toNat,.lit q.toNat] tag (some k)).getD .reject

-- The phase is fixed by the first call. Keep the next field and
-- the actual forwarded word in slots 0 and 1 until the check.
def second (b : Bytes) (w : Entry) (name : List Nat) (p : W) (tag : Nat) : Plan :=
  (inspectWorker b w name [.lit p.toNat,.arg 1] tag none).getD .reject

-- On this pass only the designated worker can produce a resume.
-- With no reply stop at that call. With a reply require its full copy.
def toward (b : Bytes) (w : Entry) (name callee : List Nat) (p : W) (tag : Nat)
    (reply : Option Nat := none) : Plan :=
  (inspectWorker b w name [.lit p.toNat,.arg 1] tag reply (some callee)).getD .reject

def foldStep (b : Bytes) (w : Entry) (name : List Nat) (t k : Nat) : Plan :=
  (inspectWorker b w name [.arg 1] t none none
    (some fun g => Payload.resume w.output g k)).getD .reject

def outerCopy (b : Bytes) (w : Entry) (name : List Nat) (p q : W) (t : Nat) : Plan :=
  (inspectWorker b w name [.lit p.toNat,.lit q.toNat] t none none (some Payload.pass)).getD .reject

def innerCopy (b : Bytes) (w : Entry) (name callee : List Nat) (p : W) (t : Nat) : Plan :=
  (inspectWorker b w name [.lit p.toNat,.arg 1] t none (some callee) (some Payload.pass)).getD .reject

-- No branch on the incoming word can supply a universal empty return.
def payloadEnd (b : Bytes) (w : Entry) (callee : List Nat) (tag k : Nat) : Bool :=
  match inspectWorker b w callee [.arg 0] tag none with
  | some (.done j []) => j == k
  | _ => false

inductive Launches (b : Bytes) (w : Entry) (name callee : List Nat) (p q : W) :
    Image → Image → W → Prop where
  | tail (t : Nat) (x y a d : W) (xs : Image) (n : W) :
      (∀ i, xs ≠ .node i []) →
      w.output[t]? = some [false,true] →
      act [x,0] (read b w name p q t) = some (.resume [a,d] none) →
      act [y,d] (toward b w name callee a t) = some (.resume [n] none) →
      Launches b w name callee p q (.node t [.word x,.ref (.node t [.word y,.ref xs])]) xs n

-- Leave both incoming words symbolic. Only a constant copied return
-- establishes the empty child for all arguments, including the exact
-- words supplied by its caller.
def leaf (b : Bytes) (w : Entry) (name : List Nat) (tag k : Nat) : Bool :=
  match inspectWorker b w name [.arg 0,.arg 1] tag none with
  | some (.done j []) => j == k
  | _ => false

-- A recursive reply is available only after processing the actual
-- child with the same register. Any nested row constructed on return
-- needs the linked copier on its complete image, including the old tail.
inductive Folds (b : Bytes) (w : Entry) (callee : List Nat) (n : W) : Image → Image → Prop where
  | empty (u k : Nat) :
      w.output[u]? = some [] → payloadEnd b w callee u k →
      Folds b w callee n (.node u []) (.node k [])
  | step {tail : Image} (t : Nat) (x : W) (r : Row) (old : Image) (out : Row) (more : List Row) :
      w.output[t]? = some [false,true] → Fits w .worker r →
      (r.fields.all Option.isSome → old = .word 0) →
      Folds b w callee n tail (r.image old) →
      Payload.evaluate (x :: n :: r.words) (foldStep b w callee t r.tag) = some (out::more) →
      (out.fields.contains none →
        Runs b w .copy (prepend more old) (prepend more old)) →
      Folds b w callee n (.node t [.word x,.ref tail]) (out.image (prepend more old))

inductive Returns (b : Bytes) (w : Entry) (name : List Nat) : W → W → Image → Image → Prop where
  | empty (p q : W) (t k : Nat) :
      w.output[t]? = some [] → leaf b w name t k →
      Returns b w name p q (.node t []) (.node k [])
  | stop {p q : W} (r : Row) (x : Image) (k : Nat) :
      Fits w .copy r → act r.words (read b w name p q r.tag) = some (.stop ⟨k,[]⟩) →
      Returns b w name p q (r.image x) (.node k [])
  | checked {p q : W} (t : Nat) (v : W) (tail : Image) (k : Nat) :
      w.output[t]? = some [false,true] →
      act [v,q] (second b w name p t) = some (.stop ⟨k,[]⟩) →
      Returns b w name p q (.node t [.word v,.ref tail]) (.node k [])
  | payload {p q : W} (callee : List Nat) (t u : Nat) (v n : W) (k : Nat) :
      w.output[t]? = some [false,true] → w.output[u]? = some [] →
      act [v,q] (toward b w name callee p t (some k)) = some (.resume [n] (some ⟨k,[]⟩)) →
      payloadEnd b w callee u k →
      Returns b w name p q (.node t [.word v,.ref (.node u [])]) (.node k [])
  | copy {p q : W} (r : Row) (x : Image) (a d : W) (k : Nat) :
      Fits w .copy r → r.fields.contains none →
      act r.words (continued b w name p q r.tag k) = some (.resume [a,d] (some ⟨k,[]⟩)) →
      Returns b w name a d x (.node k []) →
      Returns b w name p q (r.image x) (.node k [])

  | folded {p q a d n : W} {tail result : Image} (callee : List Nat) (t : Nat) (x y : W) :
      w.output[t]? = some [false,true] →
      act [x,0] (outerCopy b w name p q t) = some (.resume [a,d] none) →
      act [y,d] (innerCopy b w name callee a t) = some (.resume [n] none) →
      Folds b w callee n tail result →
      Returns b w name p q (.node t [.word x,.ref (.node t [.word y,.ref tail])]) result

-- The request-only plans may be reused only after the complete return
-- paths have checked for every possible returned constructor.
theorem close {b : Bytes} {w : Entry} {name callee : List Nat} {p q n : W}
    {input tail result : Image} (t : Nat) (phase : W)
    (sent : Launches b w name callee p q input tail n)
    (folded : Folds b w callee n tail result)
    (only : ∀ j, w.output[j]? = some [false,true] → j = t)
    (next : ∀ x a d, act [x,0] (read b w name p q t) = some (.resume [a,d] none) → a = phase)
    (outer : outerCopy b w name p q t = read b w name p q t)
    (inner : innerCopy b w name callee phase t = toward b w name callee phase t) :
    Returns b w name p q input result := by
  cases sent with
  | tail j x y a d xs m _ layout call pass =>
    obtain rfl := only j layout
    obtain rfl := next x a d call
    rw [← outer] at call
    rw [← inner] at pass
    exact .folded callee j x y layout call pass folded

-- Exactly the inputs that terminate before a second word arrives.
def BeforeSecond : Image → Prop
  | .node _ [] | .node _ [.word _,.ref (.node _ [])] => True
  | _ => False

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

-- Reuse the source packing proof. Shifting disjoint fields permits
-- OR in place of addition. Neither operand may have the sign bit set.
open HaleIR.Structural in
theorem packedRem (x y hi lo k : W) (s : Nat)
    (apart : (hi <<< s) &&& lo = 0#64)
    (positive : ((hi <<< s) ||| lo).msb = false) (divisor : k.msb = false) :
    ((y &&& lo) ||| ((x &&& hi) * BitVec.twoPow 64 s)).umod k =
      ((x &&& hi) * BitVec.twoPow 64 s + (y &&& lo)).srem k := by
  have h := Packed.sum (Packed.scale s (Packed.low x hi)) (Packed.low y lo) apart
  have sign := congrArg BitVec.msb h.2
  rw [BitVec.msb_and, positive, Bool.and_false] at sign
  rw [h.value, BitVec.mul_twoPow_eq_shiftLeft, BitVec.or_comm, BitVec.srem_eq, ← sign, divisor]
  rfl

-- Exhaustion of a masked operand is a proof for every original word.
theorem finiteField (x : W) (m : Nat) :
    ∃ i : Fin (m+1), (x &&& BitVec.ofNat 64 m) = BitVec.ofNat 64 i.val := by
  let v := x &&& BitVec.ofNat 64 m
  have bound : v.toNat < m+1 := by
    unfold v
    rw [BitVec.toNat_and]
    exact Nat.lt_succ_of_le (Nat.le_trans Nat.and_le_right (Nat.mod_le m _))
  refine ⟨⟨v.toNat,bound⟩, ?_⟩
  change v = BitVec.ofNat 64 v.toNat
  rw [BitVec.ofNat_toNat,BitVec.setWidth_eq]

end HaleWasm.Heap.Spine.Preparation
