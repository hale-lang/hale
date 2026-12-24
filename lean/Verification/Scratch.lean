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

/-- Whether an event is the release of the word the creation returned. -/
def Event.releases (release : Int) : Event → Bool
  | .call r (.result 0 :: _) [] => r == release
  | _ => false

/-- The words a call is handed after its first. -/
def Event.others (sp : Nat) (w : Nat → Nat) (e : Env) : Event → List W
  | .call _ (_ :: xs) _ => xs.map fun a => a.eval sp w e
  | _ => []

theorem Event.releases_did {release : Int} (sp : Nat) (w : Nat → Nat) (e : Env) (ev : Event)
    (n : Nat) (h : ev.releases release = true) :
    ev.did sp w e n = .call release (e.oracle 0 :: ev.others sp w e) [] (e.oracle n) := by
  unfold Event.releases at h
  split at h
  · have same := beq_iff_eq.mp h
    subst same
    simp [Event.did, Event.others, Term.eval]
  · cases h

/-- A test as one of whole words: itself where it is on eight bytes,
    and for an equality of fewer bytes the equality of the two operands
    masked to those bytes. An order on fewer bytes is not read. -/
def Test.whole (c : Test) : Option Test :=
  if c.bytes = 8 then some c
  else if c.rel = .eq ∧ c.bytes < 8 then
    some ⟨8, .band c.a (.lit (2^(8*c.bytes) - 1)), .band c.b (.lit (2^(8*c.bytes) - 1)), .eq⟩
  else none

theorem Test.whole_holds (sp : Nat) (w : Nat → Nat) (e : Env) {c d : Test}
    (h : c.whole = some d) :
    d.rel.test 8 (d.a.eval sp w e) (d.b.eval sp w e) = c.holds sp w e := by
  unfold Test.whole at h
  split at h
  · rename_i eight
    cases h
    simp [Test.holds, eight]
  · split at h
    · rename_i narrow
      cases h
      obtain ⟨eq, lt⟩ := narrow
      have m : mask c.bytes = BitVec.ofNat 64 (2^(8*c.bytes) - 1) := by
        simp [mask, Nat.not_le.mpr lt]
      have whole : ∀ v : W, v &&& mask 8 = v := fun v => by
        rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]
      simp [Test.holds, Rel.test, eq, Term.eval, whole, m]
    · cases h

/-- After the creation: on every path the release of what it returned,
    and then the return. A branch on a test of whole words, or on an
    equality of fewer bytes, is a choice of the word returned, and
    makes no event. -/
def tail (release : Int) (regs : List Nat) : Tree → Option Expr
  | .step ev (.ret v) => if ev.releases release then v.expr regs else none
  | .branch c yes no => do
    let d ← c.whole
    return .pick d.rel.cmp (← d.a.expr regs) (← d.b.expr regs)
      (← tail release regs yes) (← tail release regs no)
  | _ => none

/-- Whatever path a run takes through such a tree, it is the one
    release and the return, and the word returned is the expression. -/
theorem tail_checked {release : Int} {regs : List Nat} (sp : Nat) (e : Env) (n : Nat)
    (w : Nat → Nat) :
    ∀ (t : Tree) (x : Expr), tail release regs t = some x →
      ∃ more, t.run sp e n w = ([.call release (e.oracle 0 :: more) [] (e.oracle n)], .ret) ∧
        t.value sp e n w = x.eval (regs.map e.reg) := by
  intro t
  induction t generalizing w with
  | step ev rest _ =>
    intro x h
    cases rest with
    | ret v =>
      simp only [tail] at h
      split at h
      · rename_i ok
        refine ⟨ev.others sp w e, ?_, ?_⟩
        · simp [Tree.run, Event.releases_did sp w e ev n ok]
        · simp only [Tree.value]
          exact (Term.expr_eval regs sp _ e v x h).symm
      · cases h
    | step _ _ => simp [tail] at h
    | branch _ _ _ => simp [tail] at h
    | halt => simp [tail] at h
    | stuck _ => simp [tail] at h
  | branch c yes no ihy ihn =>
    intro x h
    simp only [tail, Option.bind_eq_bind, Option.pure_def] at h
    cases hd : c.whole with
    | none => simp [hd] at h
    | some d =>
      cases ha : d.a.expr regs with
      | none => simp [hd, ha] at h
      | some xa =>
        cases hb : d.b.expr regs with
        | none => simp [hd, ha, hb] at h
        | some xb =>
          cases hy : tail release regs yes with
          | none => simp [hd, hy] at h
          | some xy =>
            cases hn : tail release regs no with
            | none => simp [hd, hy, hn] at h
            | some xn =>
              simp [hd, ha, hb, hy, hn] at h
              subst h
              obtain ⟨my, runy, valy⟩ := ihy w xy hy
              obtain ⟨mn, runn, valn⟩ := ihn w xn hn
              have ea := Term.expr_eval regs sp w e d.a xa ha
              have eb := Term.expr_eval regs sp w e d.b xb hb
              -- Both sides return, so both expressions have a value.
              obtain ⟨wy, vy⟩ : ∃ wy, xy.eval (regs.map e.reg) = some wy := by
                have := (value_isSome sp e yes n w).mpr (by rw [runy])
                rw [valy] at this
                exact Option.isSome_iff_exists.mp this
              obtain ⟨wn, vn⟩ : ∃ wn, xn.eval (regs.map e.reg) = some wn := by
                have := (value_isSome sp e no n w).mpr (by rw [runn])
                rw [valn] at this
                exact Option.isSome_iff_exists.mp this
              have test := Test.whole_holds sp w e hd
              by_cases holds : c.holds sp w e = true
              · refine ⟨my, ?_, ?_⟩
                · simp [Tree.run, holds, runy]
                · simp [Tree.value, holds, valy, Expr.eval, ea, eb, vy, vn, Rel.select, test]
              · refine ⟨mn, ?_, ?_⟩
                · simp [Tree.run, holds, runn]
                · simp [Tree.value, holds, valn, Expr.eval, ea, eb, vy, vn, Rel.select, test]
  | ret v => intro x h; simp [tail] at h
  | halt => intro x h; simp [tail] at h
  | stuck pc => intro x h; simp [tail] at h

/-- The check: a creation in the caller's arena, and then on every path
    the release of what it returned and the return of a word that has
    an expression over the arguments. Neither call is handed an address
    in this function's frame. -/
def bracket (create release : Int) (arena : Nat) (regs : List Nat) : Tree → Option Expr
  | .step (.call c (.arg a :: _) []) rest =>
    if c == create && a == arena then tail release regs rest else none
  | _ => none

/-- A tree that passes the check meets the obligation, with the
    expression the check gives as what it returns. -/
theorem bracket_checked {create release : Int} {arena : Nat} {regs : List Nat} {t : Tree}
    (h : (bracket create release arena regs t).isSome = true) (sp : Nat) :
    Scratch create release arena sp regs t (HaleWord.run (bracket create release arena regs t)) := by
  intro e
  unfold bracket at h ⊢
  split at h
  · rename_i c a as rest
    split at h
    · rename_i ok
      simp only [Bool.and_eq_true, beq_iff_eq] at ok
      obtain ⟨rfl, rfl⟩ := ok
      cases hx : tail release regs rest with
      | none => simp [hx] at h
      | some x =>
        obtain ⟨more, run, value⟩ :=
          tail_checked (release := release) (regs := regs) sp e 1 (fun _ => 8) rest x hx
        refine ⟨as.map fun a => a.eval sp (fun _ => 8) e, more, ?_, ?_⟩
        · simp [Tree.run, Event.did, Event.width, Term.eval, run]
        · simp [Tree.value, Event.width, value, HaleWord.run]
    · simp at h
  · simp at h

/-- What a scratch entry owes where it also hands the runtime its
    caller's arena, as it does before a call the compiler has since
    removed or the reader follows: three calls and no other event. The
    first opens a subregion of the arena the caller passed, the second
    is `set` on that same arena, the third releases the subregion the
    first returned. Then it returns `f` of the arguments. What `set`
    does with the arena is not followed here: the entry makes no load,
    so nothing it returns can depend on it. -/
def ScratchSet (create release set : Int) (arena sp : Nat) (regs : List Nat) (t : Tree)
    (f : List W → Option W) : Prop :=
  ∀ e : Env, ∃ more₁ more₂ more₃,
    (t.run sp e 0 fun _ => 8) =
      ([.call create (e.reg arena :: more₁) [] (e.oracle 0),
        .call set (e.reg arena :: more₂) [] (e.oracle 1),
        .call release (e.oracle 0 :: more₃) [] (e.oracle 2)], .ret) ∧
    (t.value sp e 0 fun _ => 8) = f (regs.map e.reg)

/-- The check for that shape: the creation and `set`, each on the
    caller's arena, and then on every path the release and the return. -/
def bracketSet (create release set : Int) (arena : Nat) (regs : List Nat) : Tree → Option Expr
  | .step (.call c (.arg a :: _) []) (.step (.call s (.arg b :: _) []) rest) =>
    if c == create && a == arena && s == set && b == arena then tail release regs rest else none
  | _ => none

theorem bracketSet_checked {create release set : Int} {arena : Nat} {regs : List Nat} {t : Tree}
    (h : (bracketSet create release set arena regs t).isSome = true) (sp : Nat) :
    ScratchSet create release set arena sp regs t
      (HaleWord.run (bracketSet create release set arena regs t)) := by
  intro e
  unfold bracketSet at h ⊢
  split at h
  · rename_i c a as s b bs rest
    split at h
    · rename_i ok
      simp only [Bool.and_eq_true, beq_iff_eq] at ok
      obtain ⟨⟨⟨rfl, rfl⟩, rfl⟩, rfl⟩ := ok
      cases hx : tail release regs rest with
      | none => simp [hx] at h
      | some x =>
        obtain ⟨more, run, value⟩ :=
          tail_checked (release := release) (regs := regs) sp e 2 (fun _ => 8) rest x hx
        refine ⟨as.map fun a => a.eval sp (fun _ => 8) e,
          bs.map fun a => a.eval sp (fun _ => 8) e, more, ?_, ?_⟩
        · simp [Tree.run, Event.did, Event.width, Term.eval, run]
        · simp [Tree.value, Event.width, value, HaleWord.run]
    · simp at h
  · simp at h

/-- What a plain entry owes: for every state of the registers at
    entry, a run makes no call, load or store, it returns, and the word
    it returns is `f` of the arguments. -/
def Pure (sp : Nat) (regs : List Nat) (t : Tree) (f : List W → Option W) : Prop :=
  ∀ e : Env, (t.run sp e 0 fun _ => 8) = ([], .ret) ∧
    (t.value sp e 0 fun _ => 8) = f (regs.map e.reg)

/-- The check: a tree of returns and of branches on tests of whole
    words or on equalities of fewer bytes, with no event in it. The
    word returned is the choice on the tests, each path's word under
    it. -/
def plain (regs : List Nat) : Tree → Option Expr
  | .ret v => v.expr regs
  | .branch c yes no => do
    let d ← c.whole
    return .pick d.rel.cmp (← d.a.expr regs) (← d.b.expr regs)
      (← plain regs yes) (← plain regs no)
  | _ => none

theorem plain_runs {regs : List Nat} (sp : Nat) (e : Env) :
    ∀ (t : Tree) (x : Expr), plain regs t = some x → ∀ (site : Nat) (w : Nat → Nat),
      t.run sp e site w = ([], .ret) ∧ t.value sp e site w = x.eval (regs.map e.reg) := by
  intro t
  induction t with
  | ret v =>
    intro x h site w
    refine ⟨rfl, ?_⟩
    simp only [Tree.value]
    exact (Term.expr_eval regs sp _ e v x h).symm
  | branch c yes no ihy ihn =>
    intro x h site w
    simp only [plain, Option.bind_eq_bind, Option.pure_def] at h
    cases hd : c.whole with
    | none => simp [hd] at h
    | some d =>
      cases ha : d.a.expr regs with
      | none => simp [hd, ha] at h
      | some xa =>
        cases hb : d.b.expr regs with
        | none => simp [hd, ha, hb] at h
        | some xb =>
          cases hy : plain regs yes with
          | none => simp [hd, hy] at h
          | some xy =>
            cases hn : plain regs no with
            | none => simp [hd, hy, hn] at h
            | some xn =>
              simp [hd, ha, hb, hy, hn] at h
              subst h
              obtain ⟨runy, valy⟩ := ihy xy hy site w
              obtain ⟨runn, valn⟩ := ihn xn hn site w
              have ea := Term.expr_eval regs sp w e d.a xa ha
              have eb := Term.expr_eval regs sp w e d.b xb hb
              -- Both sides return, so both expressions have a value.
              obtain ⟨wy, vy⟩ : ∃ wy, xy.eval (regs.map e.reg) = some wy := by
                have := (value_isSome sp e yes site w).mpr (by rw [runy])
                rw [valy] at this
                exact Option.isSome_iff_exists.mp this
              obtain ⟨wn, vn⟩ : ∃ wn, xn.eval (regs.map e.reg) = some wn := by
                have := (value_isSome sp e no site w).mpr (by rw [runn])
                rw [valn] at this
                exact Option.isSome_iff_exists.mp this
              have test := Test.whole_holds sp w e hd
              by_cases holds : c.holds sp w e = true
              · exact ⟨by simp [Tree.run, holds, runy],
                  by simp [Tree.value, holds, valy, Expr.eval, ea, eb, vy, vn, Rel.select, test]⟩
              · exact ⟨by simp [Tree.run, holds, runn],
                  by simp [Tree.value, holds, valn, Expr.eval, ea, eb, vy, vn, Rel.select, test]⟩
  | step ev rest _ => intro x h; simp [plain] at h
  | halt => intro x h; simp [plain] at h
  | stuck pc => intro x h; simp [plain] at h

/-- A tree that passes the check meets the obligation, with the
    expression the check gives as what it returns. -/
theorem plain_checked {regs : List Nat} {t : Tree} (h : (plain regs t).isSome = true)
    (sp : Nat) : Pure sp regs t (HaleWord.run (plain regs t)) := by
  intro e
  cases hx : plain regs t with
  | none => simp [hx] at h
  | some x =>
    obtain ⟨run, value⟩ := plain_runs (regs := regs) sp e t x hx 0 (fun _ => 8)
    exact ⟨run, by simp [HaleWord.run, value]⟩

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
