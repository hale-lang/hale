/- An entry that works in a scratch subregion, read as a tree of events.
   The obligation is `Scratch`: every run makes two calls and no other
   event, the first opening a subregion of the caller's arena and the
   second releasing the subregion the first returned, then returns a
   word that depends on the arguments alone. It is a statement about
   runs, so any code that behaves this way meets it. `bracket` is one
   way to establish it, and `bracket_checked` is why that is enough. -/
namespace HaleTrace
open HaleWord (Expr Cmp Regions)

def Rel.cmp : Rel → Cmp
  | .eq => .eq
  | .lt => .lt
  | .le => .le

/-- A word as an expression over the entry's arguments, which arrive in
    `regs`, in order. A word a load or a call returned, an address, or a
    word the reader did not follow has no such expression. -/
def Term.expr (regs : List Nat) : Term → Option Expr
  | .arg r => if regs.idxOf r < regs.length then some (.input (regs.idxOf r)) else none
  | .lit n => some (.lit (BitVec.ofNat 64 n))
  | .plus b d => do return .add (← b.expr regs) (.lit (BitVec.ofInt 64 d))
  | .add a b => do return .add (← a.expr regs) (← b.expr regs)
  | .sub a b => do return .sub (← a.expr regs) (← b.expr regs)
  | .mul a b => do return .mul (← a.expr regs) (← b.expr regs)
  | .band a b => do return .band (← a.expr regs) (← b.expr regs)
  | .bor a b => do return .bor (← a.expr regs) (← b.expr regs)
  | .bxor a b => do return .bxor (← a.expr regs) (← b.expr regs)
  | .shl a n => do return .shl (← a.expr regs) n
  | .shr a n => do return .shr (← a.expr regs) n
  | .pick bytes rel a b t f =>
    if bytes = 8 then do
      return .pick rel.cmp (← a.expr regs) (← b.expr regs) (← t.expr regs) (← f.expr regs)
    else none
  | _ => none

theorem Rel.select (rel : Rel) (a b x y : W) :
    rel.cmp.select a b x y = if rel.test 8 a b then x else y := by
  have whole : ∀ v : W, v &&& mask 8 = v := fun v => by
    rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]
  cases rel <;> simp only [Rel.cmp, Cmp.select, Rel.test, whole] <;>
    simp [BitVec.slt, BitVec.sle]

/-- The expression evaluates, on the argument words, to the word. -/
theorem Term.expr_eval (regs : List Nat) (sp : Nat) (w : Nat → Nat) (e : Env) :
    ∀ (t : Term) (x : Expr), t.expr regs = some x →
      x.eval (regs.map e.reg) = some (t.eval sp w e) := by
  intro t
  induction t with
  | arg r =>
    intro x h
    simp only [Term.expr] at h
    split at h
    · rename_i lt
      cases h
      simp [Expr.eval, Term.eval, List.getD, List.getElem?_map, List.getElem?_eq_getElem lt,
        List.getElem_idxOf lt]
    · cases h
  | lit n => intro x h; cases h; rfl
  | plus b d ih =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases hb : b.expr regs with
    | none => simp [hb] at h
    | some xb =>
      simp [hb] at h
      subst h
      simp [Expr.eval, Term.eval, ih xb hb]
  | add a b iha ihb =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      cases hb : b.expr regs with
      | none => simp [ha, hb] at h
      | some xb =>
        simp [ha, hb] at h
        subst h
        simp [Expr.eval, Term.eval, iha xa ha, ihb xb hb]
  | sub a b iha ihb =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      cases hb : b.expr regs with
      | none => simp [ha, hb] at h
      | some xb =>
        simp [ha, hb] at h
        subst h
        simp [Expr.eval, Term.eval, iha xa ha, ihb xb hb]
  | mul a b iha ihb =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      cases hb : b.expr regs with
      | none => simp [ha, hb] at h
      | some xb =>
        simp [ha, hb] at h
        subst h
        simp [Expr.eval, Term.eval, iha xa ha, ihb xb hb]
  | band a b iha ihb =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      cases hb : b.expr regs with
      | none => simp [ha, hb] at h
      | some xb =>
        simp [ha, hb] at h
        subst h
        simp [Expr.eval, Term.eval, iha xa ha, ihb xb hb]
  | bor a b iha ihb =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      cases hb : b.expr regs with
      | none => simp [ha, hb] at h
      | some xb =>
        simp [ha, hb] at h
        subst h
        simp [Expr.eval, Term.eval, iha xa ha, ihb xb hb]
  | bxor a b iha ihb =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      cases hb : b.expr regs with
      | none => simp [ha, hb] at h
      | some xb =>
        simp [ha, hb] at h
        subst h
        simp [Expr.eval, Term.eval, iha xa ha, ihb xb hb]
  | shl a n ih =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      simp [ha] at h
      subst h
      simp [Expr.eval, Term.eval, ih xa ha]
  | shr a n ih =>
    intro x h
    simp only [Term.expr, Option.bind_eq_bind, Option.pure_def] at h
    cases ha : a.expr regs with
    | none => simp [ha] at h
    | some xa =>
      simp [ha] at h
      subst h
      simp [Expr.eval, Term.eval, ih xa ha]
  | pick bytes rel a b t f iha ihb iht ihf =>
    intro x h
    simp only [Term.expr] at h
    split at h
    · rename_i eight
      subst eight
      simp only [Option.bind_eq_bind, Option.pure_def] at h
      cases ha : a.expr regs with
      | none => simp [ha] at h
      | some xa =>
        cases hb : b.expr regs with
        | none => simp [ha, hb] at h
        | some xb =>
          cases ht : t.expr regs with
          | none => simp [ha, hb, ht] at h
          | some xt =>
            cases hf : f.expr regs with
            | none => simp [ha, hb, ht, hf] at h
            | some xf =>
              simp [ha, hb, ht, hf] at h
              subst h
              simp only [Expr.eval, iha xa ha, ihb xb hb, iht xt ht, ihf xf hf, Term.eval,
                Option.bind_eq_bind, Option.pure_def, Option.bind_some, Rel.select]
    · cases h
  | frame off => intro x h; cases h
  | image a => intro x h; cases h
  | read s => intro x h; cases h
  | result s => intro x h; cases h
  | fresh n => intro x h; cases h

/-- What an entry in a scratch subregion owes. `create` and `release`
    are the two routines, `arena` is where the caller's arena arrives
    and `regs` where the arguments do. For every state of the machine
    at entry and whatever the calls return: the run is the two calls,
    the first given the caller's arena and the second the word the
    first returned, it returns, and the word it returns is `f` of the
    arguments. No other call, load or store happens. -/
def Scratch (create release : Int) (arena sp : Nat) (regs : List Nat) (t : Tree)
    (f : List W → Option W) : Prop :=
  ∀ e : Env, ∃ more₁ more₂,
    (t.run sp e 0 fun _ => 8) =
      ([.call create (e.reg arena :: more₁) [] (e.oracle 0),
        .call release (e.oracle 0 :: more₂) [] (e.oracle 1)], .ret) ∧
    (t.value sp e 0 fun _ => 8) = f (regs.map e.reg)

/-- The check: a tree of exactly that shape whose returned word has an
    expression over the arguments. Neither call is handed an address in
    this function's frame. -/
def bracket (create release : Int) (arena : Nat) (regs : List Nat) : Tree → Option Expr
  | .step (.call c (.arg a :: _) []) (.step (.call r (.result 0 :: _) []) (.ret v)) =>
    if c == create && r == release && a == arena then v.expr regs else none
  | _ => none

/-- A tree that passes the check meets the obligation, with the
    expression the check gives as what it returns. -/
theorem bracket_checked {create release : Int} {arena : Nat} {regs : List Nat} {t : Tree}
    (h : (bracket create release arena regs t).isSome = true) (sp : Nat) :
    Scratch create release arena sp regs t (HaleWord.run (bracket create release arena regs t)) := by
  intro e
  unfold bracket at h ⊢
  split at h
  · rename_i c a as r xs v
    split at h
    · rename_i ok
      simp only [Bool.and_eq_true, beq_iff_eq] at ok
      obtain ⟨⟨rfl, rfl⟩, rfl⟩ := ok
      refine ⟨as.map fun a => a.eval sp (fun _ => 8) e,
        xs.map fun a => a.eval sp (fun s => if s = 0 then 8 else 8) e, ?_, ?_⟩
      · simp [Tree.run, Event.did, Event.width, Term.eval]
      · cases hv : v.expr regs with
        | none => simp [hv] at h
        | some x =>
          simp [Tree.value, HaleWord.run]
          exact (Term.expr_eval regs sp _ e v x hv).symm
    · simp at h
  · simp at h

/-- The region calls of a run, replayed on the subregion contract. A
    creation has to be of a fresh child of the parent and a release of
    the newest one. -/
def regions (create release : Int) : List Did → Regions → Option Regions
  | [], r => some r
  | .call t (a :: _) _ res :: ds, r =>
    if t = create then
      if a = r.parent then (r.create res).bind (regions create release ds) else none
    else if t = release then (r.release a).bind (regions create release ds)
    else regions create release ds r
  | _ :: ds, r => regions create release ds r

/-- Under the contract, such an entry returns with the regions as it
    found them: the subregion it opened is released before it returns.
    The premises are the contract's: the arena it was given is the
    parent, and the child the creation returned is fresh. -/
theorem Scratch.balanced {create release : Int} {arena sp : Nat} {regs : List Nat} {t : Tree}
    {f : List W → Option W} (h : Scratch create release arena sp regs t f)
    (differ : create ≠ release) (e : Env) (r : Regions) (parent : r.parent = e.reg arena)
    (fresh : (r.create (e.oracle 0)).isSome = true) :
    regions create release (t.run sp e 0 fun _ => 8).1 r = some r := by
  obtain ⟨m1, m2, run, _⟩ := h e
  rw [run]
  cases hc : r.create (e.oracle 0) with
  | none => simp [hc] at fresh
  | some inside =>
    have back : inside.release (e.oracle 0) = some r := by
      unfold Regions.create at hc
      unfold guard at hc
      split at hc
      · simp at hc
        subst hc
        simp [Regions.release, guard]
      · cases hc
    simp [regions, parent, hc, back, Ne.symm differ]

end HaleTrace
