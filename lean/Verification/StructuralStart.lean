/- A retained caller may prepare the history before entering a stream.
   Keep the prepared pointer opaque until the worker consumes it and
   apply the ordinary copy reader to the returned image. -/
namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

structure StreamStart where
  name : List Nat
  prior : Entry
  -- Zero-based source argument of the control word, before removing history.
  control : Nat

private def startWalk (c : Code) (prior control : Nat) :
    Tree → Frame → Option Nat → Option Unit
  | .ret v,t,_ => do
    guard (!t.live && t.child && t.result.isSome)
    let some .copied := t.get v | none
    pure ()
  | .step (.call f args []) rest,t,prepared => do
    let next := t.sites.length
    if f == prior then
      guard (prepared.isNone && !t.child && t.scopes.head?.any Prod.snd)
      let [a,h,w] := args | none
      let some .arena := t.get a | none
      let some .held := t.get h | none
      guard ((← scalar t w) == .arg control)
      startWalk c prior control rest {t with sites := t.sites ++ [none]} (some next)
    else if f == c.self then
      let some j := prepared | none
      guard (!t.child && t.scopes.head?.any Prod.snd && args.length == t.args.length)
      let a::x::w::(.result k)::ws := args | none
      let some .arena := t.get a | none
      let some .wrapper := t.get x | none
      let words ← (w::ws).mapM (scalar t)
      guard (j == k && words == (List.range words.length).map Term.arg)
      let u := {t with sites := t.sites ++ [some .result], child := true, arguments := words}
      startWalk c prior control rest u none
    else
      if c.copy.any (fun i => f == i) then
        guard (t.child && t.scopes.head?.any Prod.snd)
      else
        match c.roles.lookup f with
        | some .create | some .set | some .release => pure ()
        | _ => none
      let (v,u) ← call c t f args
      startWalk c prior control rest {u with sites := u.sites ++ [v]} prepared
  | _,_,_ => none

def readStart (b : Bytes) (s : Stream) (a : StreamStart) : Option Unit := do
  let n := s.worker.forwarded
  guard (n ≤ 29 && 2 < a.control && a.control ≤ n+1 && a.prior.forwarded == 1)
  guard (a.prior.input == s.history.input && a.prior.output == s.history.output)
  let m ← openModule b
  let name ← privateIndex b a.name
  let prior ← privateIndex b a.prior.name
  let worker ← privateIndex b s.worker.name
  let copy ← privateIndex b s.worker.copier
  let rt ← Trace.roles b
  let ids := [name,prior,worker,copy]
  guard (ids.eraseDups.length == ids.length && ids.all fun i => (rt.lookup (i : Int)).isNone)
  let signature := [96,3+n,127,127,126,127] ++ List.replicate (n-1) 126 ++ [1,127]
  let _ ← entryBody m name signature
  let _ ← entryBody m worker signature
  let _ ← entryBody m prior [96,3,127,127,126,1,127]
  let _ ← entryBody m copy [96,2,127,127,1,127]
  let create := rt.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b name [0] create
  let args := [Cell.arena,.wrapper,.scalar (.arg 0),.held] ++
    (List.range (n-1)).map fun j => .scalar (.arg (j+1))
  startWalk ⟨worker,some copy,rt,s.worker.output⟩ prior (a.control-2) tree {args} none

def Starts (b : Bytes) (s : Stream) (a : StreamStart)
    (input history : Image) (regs : List W) (out : Image) : Prop :=
  readStart b s a = some () ∧
  ∃ prepared result, Processes b a.prior [regs[a.control-2]?.getD 0] history prepared ∧
    Streams b s input prepared regs result ∧ Runs b s.worker .copy result out

-- A low-mask check on the wrapping predecessor can establish positivity
-- before a signed comparison. In the low range, adding one cannot wrap.
theorem positiveOrLarge (x : BitVec 64) :
    0 < x.toInt ∨ 2^63 - 1 ≤ (x + 18446744073709551615#64).toNat := by
  let y := x + 18446744073709551615#64
  by_cases h : 2^63 - 1 ≤ y.toNat
  · exact .inr h
  left
  have plus : y + 1#64 = x := by
    dsimp only [y]
    rw [BitVec.add_assoc, show 18446744073709551615#64 + 1#64 = 0#64 from rfl, BitVec.add_zero]
  have one : (1#64).toNat = 1 := rfl
  have sum := BitVec.toNat_add_of_lt (x := y) (y := 1#64) (by rw [one]; omega)
  rw [plus, one] at sum
  rw [BitVec.toInt_eq_toNat_of_lt (by omega)]
  omega

end HaleWasm.Heap.Spine
