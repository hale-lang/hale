/- The ordered routine of a source function on the terms of
   `LinkedBuffer`, and the theorem that joins the two sides. The
   parameters arrive in registers: an array as its address and a scalar
   as its word. Nothing is assumed about how two arrays lie. -/
namespace HaleTrace.Arrays
open HaleIR HaleIR.Buffer HaleIR.Buffer.Source HaleIR.Buffer.LittleEndian

/-- A flag of a source expression, with its comparisons on terms. -/
inductive Flag where
  | lit (b : Bool)
  | test (r : Rel) (a b : Term)
  | no (p : Flag)
  | both (p q : Flag)
  | either (p q : Flag)

/-- The choice of one of two terms by a flag, one comparison at a time. -/
def Flag.pick : Flag → Term → Term → Term
  | .lit b, t, f => bif b then t else f
  | .test r a b, t, f => .pick 8 r a b t f
  | .no p, t, f => p.pick f t
  | .both p q, t, f => p.pick (q.pick t f) f
  | .either p q, t, f => p.pick t (q.pick t f)

def Flag.within (N : Nat) : Flag → Bool
  | .lit _ => true
  | .test _ a b => a.within N && b.within N
  | .no p => p.within N
  | .both p q | .either p q => p.within N && q.within N

def Flag.value (reg c : Nat → W) : Flag → Bool
  | .lit b => b
  | .test r a b => r.test 8 (a.word reg c) (b.word reg c)
  | .no p => !p.value reg c
  | .both p q => p.value reg c && q.value reg c
  | .either p q => p.value reg c || q.value reg c

theorem Flag.pick_word (reg c : Nat → W) (p : Flag) : ∀ t f : Term,
    (p.pick t f).word reg c = if p.value reg c then t.word reg c else f.word reg c := by
  induction p with
  | lit b => intro t f; cases b <;> rfl
  | test r a b => intro t f; rfl
  | no p ih => intro t f; rw [Flag.pick, ih, Flag.value]; cases p.value reg c <;> rfl
  | both p q ihp ihq | either p q ihp ihq =>
    intro t f
    rw [Flag.pick, ihp, ihq, Flag.value]
    cases p.value reg c <;> cases q.value reg c <;> rfl

theorem Flag.pick_within {N : Nat} (p : Flag) : ∀ t f : Term, p.within N = true →
    t.within N = true → f.within N = true → (p.pick t f).within N = true := by
  induction p with
  | lit b => intro t f _ ht hf; cases b <;> assumption
  | test r a b =>
    intro t f h ht hf
    simp only [Flag.within, Bool.and_eq_true] at h
    simp [Flag.pick, Term.within, h.1, h.2, ht, hf]
  | no p ih => intro t f h ht hf; exact ih f t h hf ht
  | both p q ihp ihq =>
    intro t f h ht hf
    simp only [Flag.within, Bool.and_eq_true] at h
    exact ihp _ _ h.1 (ihq _ _ h.2 ht hf) hf
  | either p q ihp ihq =>
    intro t f h ht hf
    simp only [Flag.within, Bool.and_eq_true] at h
    exact ihp _ _ h.1 ht (ihq _ _ h.2 ht hf)

/-- What an expression is on terms: a word or a flag. -/
abbrev Form : Ty → Type
  | .word => Term
  | .flag => Flag

/-- A source expression on terms, over one term for each input. A
    repeated sum is not followed. -/
def ofExpr {n : Nat} (env : Fin n → Term) : {ty : Ty} → HaleIR.Expr n ty → Option (Form ty)
  | _, .lit x => some (.lit x.toNat)
  | _, .arg i => some (env i)
  | _, .neg x => (ofExpr env x).map (.sub (.lit 0) ·)
  | _, .add x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.add a ·)
  | _, .sub x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.sub a ·)
  | _, .mul x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.mul a ·)
  | _, .band x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.band a ·)
  | _, .bor x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.bor a ·)
  | _, .bxor x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.bxor a ·)
  | _, .shl x k => (ofExpr env x).map (.shl · k.val)
  | _, .shr x k => (ofExpr env x).map (.shr · k.val)
  | _, .eq x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.test .eq a ·)
  | _, .lt x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.test .lt a ·)
  | _, .le x y => (ofExpr env x).bind fun a => (ofExpr env y).map (.test .le a ·)
  | _, .choose p t f => (ofExpr env p).bind fun p => (ofExpr env t).bind fun t =>
      (ofExpr env f).map (p.pick t ·)
  | _, .flag b => some (.lit b)
  | _, .negated p => (ofExpr env p).map .no
  | _, .both p q => (ofExpr env p).bind fun a => (ofExpr env q).map (.both a ·)
  | _, .either p q => (ofExpr env p).bind fun a => (ofExpr env q).map (.either a ·)
  | _, .repeatAdd _ _ _ => none

def ofWord {n : Nat} (env : Fin n → Term) (x : HaleIR.Expr n .word) : Option Term := ofExpr env x

/-- The form stands for the value. -/
def Form.Is (reg c : Nat → W) (N : Nat) : (ty : Ty) → Form ty → ty.denote → Prop
  | .word, t, x => t.within N = true ∧ t.word reg c = x
  | .flag, p, b => p.within N = true ∧ p.value reg c = b

theorem ofExpr_is {n N : Nat} {env : Fin n → Term} {reg c : Nat → W} {ρ : HaleIR.Inputs n}
    (h : ∀ i, (env i).within N = true ∧ (env i).word reg c = ρ i) {ty : Ty}
    (x : HaleIR.Expr n ty) : ∀ u, ofExpr env x = some u → Form.Is reg c N ty u (HaleIR.eval ρ x) := by
  induction x with
  | lit x =>
    intro u eq
    simp only [ofExpr, Option.some.injEq] at eq
    subst eq
    exact ⟨rfl, by simp [Term.word, Term.eval, HaleIR.eval]⟩
  | arg i =>
    intro u eq
    simp only [ofExpr, Option.some.injEq] at eq
    subst eq
    exact h i
  | neg x ih | shl x k ih | shr x k ih =>
    intro u eq
    cases hx : ofExpr env x with
    | none => simp [ofExpr, hx] at eq
    | some a =>
      simp only [ofExpr, hx, Option.map_some, Option.some.injEq] at eq
      subst eq
      obtain ⟨p, q⟩ := ih a hx
      refine ⟨by simp [Term.within, p], ?_⟩
      simp only [Term.word, Term.eval] at q ⊢
      rw [q]
      simp [HaleIR.eval]
  | add x y ihx ihy | sub x y ihx ihy | mul x y ihx ihy | band x y ihx ihy
  | bor x y ihx ihy | bxor x y ihx ihy =>
    intro u eq
    cases hx : ofExpr env x with
    | none => simp [ofExpr, hx] at eq
    | some a =>
    cases hy : ofExpr env y with
    | none => simp [ofExpr, hx, hy] at eq
    | some b =>
      simp only [ofExpr, hx, hy, Option.bind_some, Option.map_some, Option.some.injEq] at eq
      subst eq
      obtain ⟨p, q⟩ := ihx a hx
      obtain ⟨p', q'⟩ := ihy b hy
      refine ⟨by simp [Term.within, p, p'], ?_⟩
      simp only [Term.word, Term.eval] at q q' ⊢
      rw [q, q']
      simp [HaleIR.eval]
  | eq x y ihx ihy | lt x y ihx ihy | le x y ihx ihy =>
    intro u eq
    cases hx : ofExpr env x with
    | none => simp [ofExpr, hx] at eq
    | some a =>
    cases hy : ofExpr env y with
    | none => simp [ofExpr, hx, hy] at eq
    | some b =>
      simp only [ofExpr, hx, hy, Option.bind_some, Option.map_some, Option.some.injEq] at eq
      subst eq
      obtain ⟨p, q⟩ := ihx a hx
      obtain ⟨p', q'⟩ := ihy b hy
      refine ⟨by simp [Flag.within, p, p'], ?_⟩
      simp only [Flag.value, q, q']
      simp [HaleIR.eval, Rel.test, mask_eight, BitVec.slt, BitVec.sle] <;> exact Bool.eq_iff_iff.mpr (by simp)
  | choose p t f ihp iht ihf =>
    intro u eq
    cases hp : ofExpr env p with
    | none => simp [ofExpr, hp] at eq
    | some a =>
    cases ht : ofExpr env t with
    | none => simp [ofExpr, hp, ht] at eq
    | some r =>
    cases hf : ofExpr env f with
    | none => simp [ofExpr, hp, ht, hf] at eq
    | some s =>
      simp only [ofExpr, hp, ht, hf, Option.bind_some, Option.map_some, Option.some.injEq] at eq
      subst eq
      obtain ⟨p₁, q⟩ := ihp a hp
      obtain ⟨p₃, q₃⟩ := iht r ht
      obtain ⟨p₄, q₄⟩ := ihf s hf
      refine ⟨Flag.pick_within a r s p₁ p₃ p₄, ?_⟩
      rw [Flag.pick_word, q, q₃, q₄]
      simp [HaleIR.eval]
  | flag b =>
    intro u eq
    simp only [ofExpr, Option.some.injEq] at eq
    subst eq
    exact ⟨rfl, rfl⟩
  | negated p ih =>
    intro u eq
    cases hp : ofExpr env p with
    | none => simp [ofExpr, hp] at eq
    | some a =>
      simp only [ofExpr, hp, Option.map_some, Option.some.injEq] at eq
      subst eq
      obtain ⟨w, q⟩ := ih a hp
      refine ⟨w, ?_⟩
      simp only [Flag.value, q]
      simp [HaleIR.eval]
  | both x y ihx ihy | either x y ihx ihy =>
    intro u eq
    cases hx : ofExpr env x with
    | none => simp [ofExpr, hx] at eq
    | some a =>
    cases hy : ofExpr env y with
    | none => simp [ofExpr, hx, hy] at eq
    | some b =>
      simp only [ofExpr, hx, hy, Option.bind_some, Option.map_some, Option.some.injEq] at eq
      subst eq
      obtain ⟨p, q⟩ := ihx a hx
      obtain ⟨p', q'⟩ := ihy b hy
      refine ⟨by simp [Flag.within, p, p'], ?_⟩
      simp only [Flag.value, q, q']
      simp [HaleIR.eval]
  | _ => intro u eq; simp [ofExpr] at eq

theorem ofWord_word {n N : Nat} {env : Fin n → Term} {reg c : Nat → W} {ρ : HaleIR.Inputs n}
    (h : ∀ i, (env i).within N = true ∧ (env i).word reg c = ρ i)
    (x : HaleIR.Expr n .word) (u : Term) (eq : ofWord env x = some u) :
      u.within N = true ∧ u.word reg c = (HaleIR.eval ρ x : W) := ofExpr_is h x u eq

/-- The condition for an index to lie in an array of `n` words. -/
def bound (tests : List (Test × Bool)) (i : Term) (n : Nat) : List Condition :=
  if confined tests i n then [] else [⟨tests, .inside i n⟩]

theorem bound_word {tests : List (Test × Bool)} {i : Term} {n : Nat} {reg c : Nat → W}
    (ok : Holds (bound tests i n)) (took : Taken reg c tests) :
    0 ≤ (i.word reg c).toInt ∧ (i.word reg c).toInt < n := by
  unfold bound at ok
  split at ok
  · rename_i h; exact confined_inside h took
  · exact ok.1 reg c took

/-- The address of element `i` of parameter `p`. -/
def element (at_ : Nat → Nat) (p : Nat) (i : Term) : Term := .add (.arg (at_ p)) (.shl i 3)

/-- The bytes of the arrays a function declares. -/
def Declared (widths : List (Option Nat)) (v : View) (a : W) : Prop :=
  ∃ p n, widths[p]? = some (some n) ∧ (a - v.base p).toNat < 8 * n

theorem declared_covers {widths : List (Option Nat)} {v : View} {p i : Nat}
    (lt : i < widths[p]?.join.getD 0) :
    Covers (Declared widths v) (v.base p + BitVec.ofNat 64 (8 * i)) 8 := by
  intro k hk
  cases h : widths[p]? with
  | none => simp [h] at lt
  | some n =>
    cases n with
    | none => simp [h] at lt
    | some n =>
      simp only [h, Option.join_some, Option.getD_some] at lt
      refine ⟨p, n, h, ?_⟩
      have : v.base p + BitVec.ofNat 64 (8 * i) + BitVec.ofNat 64 k - v.base p =
          BitVec.ofNat 64 (8 * i + k) := by
        rw [BitVec.ofNat_add]; grind
      rw [this, BitVec.toNat_ofNat]
      exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) (by omega)

def Code.check (widths : List (Option Nat)) (at_ : Nat → Nat) :
    {n : Nat} → Code n → (Fin n → Term) → Path → Option (List Nat) → Rest → Option (List Condition)
  | _, .pure body, env, s, rest, k =>
    if rest.isSome then none else do k (← ofWord env body.project) s
  | _, .range lo hi inclusive next, env, s, rest, k =>
    let stop := if inclusive then hi + 1 else hi
    if rest.isSome then none else
      Code.check widths at_ next env s (some (List.range' lo (stop - lo))) k
  | _, .iteration next, env, s, rest, k =>
    match rest with
    | some (j :: js) => Code.check widths at_ next (Program.extend env (.lit (BitVec.ofNat 64 j).toNat)) s (some js) k
    | _ => none
  | _, .done next, env, s, rest, k =>
    match rest with
    | some [] => Code.check widths at_ next env s none k
    | _ => none
  | _, .save x next, env, s, rest, k => do
    (← ofWord env x).force fun x => Code.check widths at_ next (Program.extend env x) s rest k
  | _, .load p i next, env, s, rest, k => do
    let i ← ofWord env i
    i.force fun i =>
    let r := (s.visit (element at_ p i)).read (element at_ p i)
    r.1.force fun x => r.2.force fun u => return bound s.tests i (widths[p]?.join.getD 0) ++
      (← Code.check widths at_ next (Program.extend env x) u rest k)
  | _, .store p i x next, env, s, rest, k => do
    let i ← ofWord env i
    let x ← ofWord env x
    i.force fun i => x.force fun x =>
    ((s.visit (element at_ p i)).write (element at_ p i) x).force fun u => return bound s.tests i (widths[p]?.join.getD 0) ++
      (← Code.check widths at_ next env u rest k)
  | _, .call (k := j) _ body args next, env, s, rest, k =>
    if (List.finRange j).all fun i => (ofWord env (args i)).isSome then
      Code.check widths at_ body (fun i => (ofWord env (args i)).getD (.lit 0)) s none fun y u =>
        Code.check widths at_ next (Program.extend env y) u rest k
    else none
  | _, .branch p yes no, env, s, rest, k => do
    let .test r a b ← ofExpr env p | none
    a.force fun a => b.force fun b =>
    let t : Test := ⟨8, a, b, r⟩
    return (← possible ((t,true) :: s.tests)
        (Code.check widths at_ yes env {s with tests := (t,true) :: s.tests} rest k)) ++
      (← possible ((t,false) :: s.tests)
        (Code.check widths at_ no env {s with tests := (t,false) :: s.tests} rest k))

theorem word_load (v : View) (d : Output) (m : Memory) :
    d.word (view v) m = Heap.load m d.addr 8 := by
  change BitVec.ofNat 64 (HaleMemory.readLE (pad _) 0 8) = BitVec.ofNat 64 _
  apply congrArg
  apply agree
  intro i hi
  simp [pad, hi]

theorem put_store (v : View) (d : Output) (m : Memory) (x : W) :
    put (codec v) d m x = Heap.store m d.addr 8 x := by
  funext a
  unfold put Heap.store
  split <;> rfl

theorem element_address {base i : W} (ok : 0 ≤ i.toInt) :
    base + BitVec.ofNat 64 (8 * i.toInt.toNat) = base + i <<< 3 := by
  have : i.toInt.toNat = i.toNat := by rw [BitVec.toInt_eq_toNat_cond] at *; split at * <;> omega
  rw [this]
  congr 1
  apply BitVec.eq_of_toNat_eq
  simp only [BitVec.toNat_ofNat, BitVec.toNat_shiftLeft, Nat.shiftLeft_eq]
  congr 1
  omega

variable {reg : Nat → W} {m : Heap}

def _root_.HaleTrace.Env.On {n : Nat} (env : Fin n → Term) (ρ : HaleIR.Inputs n) (s : Path) (reg : Nat → W)
    (m : Heap) : Prop := ∀ i, (env i).within s.reads.length = true ∧ s.word reg m (env i) = ρ i

theorem _root_.HaleTrace.Env.On.keep {n : Nat} {env : Fin n → Term} {ρ : HaleIR.Inputs n} {s u : Path}
    (h : Env.On env ρ s reg m) (ext : Extends s.reads u.reads) : Env.On env ρ u reg m :=
  fun i => ⟨within_mono ext.length (h i).1, (Path.word_keep ext m (h i).1).trans (h i).2⟩

theorem _root_.HaleTrace.Env.On.extend {n : Nat} {env : Fin n → Term} {ρ : HaleIR.Inputs n} {s : Path}
    (h : Env.On env ρ s reg m) {t : Term} {x : W} (small : t.within s.reads.length = true)
    (eq : s.word reg m t = x) : Env.On (Program.extend env t) (Program.extend ρ x) s reg m := by
  intro i
  unfold Program.extend
  split
  · exact h _
  · exact ⟨small, eq⟩

theorem Code.check_execute (widths : List (Option Nat)) (at_ : Nat → Nat) (v : View)
    (placed : ∀ p, v.base p = reg (at_ p)) :
    ∀ {n : Nat} (code : Code n) (env : Fin n → Term) (ρ : HaleIR.Inputs n) (s : Path)
      (rest : Option (List Nat)) (k : Rest) (cs : List Condition),
      Code.check widths at_ code env s rest k = some cs → Holds cs → s.On (Declared widths v) reg m →
      Env.On env ρ s reg m →
      ∃ y after, Source.execute widths (codec v) code ρ (s.heap reg m) rest = some (y, after) ∧
        Ended (Declared widths v) reg m s k y after := by
  intro n code
  induction code with
  | pure body =>
    intro env ρ s rest k cs h ok on known
    cases rest with
    | some r => simp [Code.check] at h
    | none =>
    cases hx : ofWord env body.project with
    | none => simp [Code.check, hx] at h
    | some u =>
      simp only [Code.check, Option.isSome_none, Bool.false_eq_true, ite_false, hx,
        Option.bind_eq_bind, Option.bind_some] at h
      obtain ⟨small, value⟩ := ofWord_word known _ _ hx
      rw [Program.correct] at value
      exact ⟨_, _, rfl, s, u, cs, h, ok, on, .refl _, small, value, rfl⟩
  | range lo hi inclusive next ih =>
    intro env ρ s rest k cs h ok on known
    cases rest with
    | some r => simp [Code.check] at h
    | none =>
      simp only [Code.check, Option.isSome_none, Bool.false_eq_true, ite_false] at h
      simp only [Source.execute, Option.isSome_none, Bool.false_eq_true, ite_false]
      exact ih env ρ s _ k cs h ok on known
  | iteration next ih =>
    intro env ρ s rest k cs h ok on known
    match rest, h with
    | some (j :: js), h =>
      simp only [Code.check] at h
      simp only [Source.execute]
      exact ih _ _ s _ k cs h ok on
        (known.extend rfl (by
          change BitVec.ofNat 64 (BitVec.ofNat 64 j).toNat = _
          rw [BitVec.ofNat_toNat, BitVec.setWidth_eq]))
    | some [], h => simp [Code.check] at h
    | none, h => simp [Code.check] at h
  | done next ih =>
    intro env ρ s rest k cs h ok on known
    match rest, h with
    | some [], h => exact ih env ρ s none k cs h ok on known
    | some (j :: js), h => simp [Code.check] at h
    | none, h => simp [Code.check] at h
  | save x next ih =>
    intro env ρ s rest k cs h ok on known
    cases hx : ofWord env x with
    | none => simp [Code.check, Term.force_eq, hx] at h
    | some u =>
      simp only [Code.check, Term.force_eq, hx, Option.bind_eq_bind, Option.bind_some] at h
      obtain ⟨small, value⟩ := ofWord_word known _ _ hx
      exact ih _ _ s rest k cs h ok on (known.extend small value)
  | load p i next ih =>
    intro env ρ s rest k cs h ok on known
    cases hi : ofWord env i with
    | none => simp [Code.check, Term.force_eq, Path.force_eq, hi] at h
    | some j =>
    simp only [Code.check, Term.force_eq, Path.force_eq, hi, Option.bind_eq_bind, Option.bind_some, Option.pure_def] at h
    obtain ⟨small, value⟩ := ofWord_word known _ _ hi
    have near : (element at_ p j).within s.reads.length = true := by
      simp [element, Term.within, small]
    cases hn : Code.check widths at_ next
        (Program.extend env ((s.visit (element at_ p j)).read (element at_ p j)).1)
        ((s.visit (element at_ p j)).read (element at_ p j)).2 rest k with
    | none => simp [hn] at h
    | some more =>
    simp only [hn, Option.bind_some, Option.some.injEq] at h
    subst h
    obtain ⟨lo, hi'⟩ := bound_word ok.append.1 on.taken
    rw [value] at lo hi'
    have there : v.base p + BitVec.ofNat 64 (8 * (HaleIR.eval ρ i : W).toInt.toNat) =
        s.word reg m (element at_ p j) := by
      rw [element_address lo, placed, ← value]; rfl
    have on := on.visit near (by rw [← there]; exact declared_covers (by omega))
    obtain ⟨on', ext, small', heap, got⟩ := on.read near
    simp only [Source.execute, Source.address]
    rw [ite_eq_left ⟨lo, by omega⟩]
    simp only [Option.bind_eq_bind, Option.bind_some, word_load]
    have word : Heap.load (s.heap reg m)
        (Output.addr ⟨(view v).base p, (view v).allocation p, widths[p]?.join.getD 0,
          (HaleIR.eval ρ i : W).toInt.toNat⟩) 8 =
        ((s.visit (element at_ p j)).read (element at_ p j)).2.word reg m
          ((s.visit (element at_ p j)).read (element at_ p j)).1 := by
      refine Eq.trans ?_ got.symm
      exact congrArg (fun a => Heap.load (s.heap reg m) a 8) there
    rw [word, show s.heap reg m = _ from heap.symm]
    have ext : Extends s.reads ((s.visit (element at_ p j)).read (element at_ p j)).2.reads := ext
    obtain ⟨y, after, run, ended⟩ := ih _ _ _ rest k more hn ok.append.2 on'
      ((known.keep ext).extend small' rfl)
    exact ⟨y, after, run, ended.earlier ext⟩
  | store p i x next ih =>
    intro env ρ s rest k cs h ok on known
    cases hi : ofWord env i with
    | none => simp [Code.check, Term.force_eq, Path.force_eq, hi] at h
    | some j =>
    cases hx : ofWord env x with
    | none => simp [Code.check, Term.force_eq, Path.force_eq, hi, hx] at h
    | some u =>
    simp only [Code.check, Term.force_eq, Path.force_eq, hi, hx, Option.bind_eq_bind, Option.bind_some, Option.pure_def] at h
    obtain ⟨small, value⟩ := ofWord_word known _ _ hi
    obtain ⟨small', value'⟩ := ofWord_word known _ _ hx
    have near : (element at_ p j).within s.reads.length = true := by
      simp [element, Term.within, small]
    cases hn : Code.check widths at_ next env ((s.visit (element at_ p j)).write (element at_ p j) u) rest k with
    | none => simp [hn] at h
    | some more =>
    simp only [hn, Option.bind_some, Option.some.injEq] at h
    subst h
    obtain ⟨lo, hi'⟩ := bound_word ok.append.1 on.taken
    rw [value] at lo hi'
    have there : v.base p + BitVec.ofNat 64 (8 * (HaleIR.eval ρ i : W).toInt.toNat) =
        s.word reg m (element at_ p j) := by
      rw [element_address lo, placed, ← value]; rfl
    have on := on.visit near (by rw [← there]; exact declared_covers (by omega))
    obtain ⟨on', heap⟩ := on.write near small'
    simp only [Source.execute, Source.address]
    rw [ite_eq_left ⟨lo, by omega⟩]
    simp only [Option.bind_eq_bind, Option.bind_some, put_store]
    have left : Heap.store (s.heap reg m)
        (Output.addr ⟨(view v).base p, (view v).allocation p, widths[p]?.join.getD 0,
          (HaleIR.eval ρ i : W).toInt.toNat⟩) 8 (HaleIR.eval ρ x : W) =
        ((s.visit (element at_ p j)).write (element at_ p j) u).heap reg m := by
      refine Eq.trans ?_ heap.symm
      change Heap.store (s.heap reg m) _ 8 _ = Heap.store (s.heap reg m) (s.word reg m _) 8 (s.word reg m _)
      rw [← there, ← value']; rfl
    rw [left]
    exact ih _ _ _ rest k more hn ok.append.2 on' known
  | call fn body args next inner outer =>
    intro env ρ s rest k cs h ok on known
    simp only [Code.check] at h
    split at h
    · rename_i all
      have each : ∀ i, ∃ u, ofWord env (args i) = some u := fun i =>
        Option.isSome_iff_exists.mp (List.all_eq_true.mp all i (List.mem_finRange i))
      obtain ⟨y, after, run, u, t, more, go, ok', on', ext, small, value, heap⟩ :=
        inner _ (fun i => HaleIR.eval ρ (args i)) s none _ cs h ok on (by
          intro i
          obtain ⟨u, hu⟩ := each i
          simp only [hu, Option.getD_some]
          exact ofWord_word known _ _ hu)
      obtain ⟨z, last, run', ended⟩ := outer _ _ u rest k more go ok' on'
        ((known.keep ext).extend small value)
      refine ⟨z, last, ?_, ended.earlier ext⟩
      simp only [Source.execute, run, Option.bind_eq_bind, Option.bind_some, ← heap]
      exact run'
    · cases h
  | branch p yes no ihy ihn =>
    intro env ρ s rest k cs h ok on known
    cases hp : ofExpr env p with
    | none => simp [Code.check, Term.force_eq, hp] at h
    | some f =>
    cases f with
    | lit | no | both | either => simp [Code.check, Term.force_eq, hp] at h
    | test r a b =>
    obtain ⟨small, value⟩ := ofExpr_is known p (.test r a b) hp
    simp only [Flag.within, Bool.and_eq_true] at small
    obtain ⟨pa, pb⟩ := small
    simp only [Code.check, Term.force_eq, hp, Option.bind_eq_bind, Option.bind_some, Option.pure_def] at h
    have next : ∀ w, (HaleIR.eval ρ p : Bool) = w →
        Path.On (Declared widths v) {s with tests := (⟨8, a, b, r⟩, w) :: s.tests} reg m := by
      intro w hv
      refine ⟨⟨on.good.ordered, on.good.cells⟩, ?_, ⟨value.trans hv, on.taken⟩, on.places⟩
      intro q hq
      rcases List.mem_cons.mp hq with rfl | hq
      · simp [Test.within, pa, pb]
      · exact on.tests q hq
    cases hy : possible ((⟨8, a, b, r⟩, true) :: s.tests)
        (Code.check widths at_ yes env {s with tests := (⟨8, a, b, r⟩, true) :: s.tests} rest k) with
    | none => simp [hy] at h
    | some ys =>
    cases hn : possible ((⟨8, a, b, r⟩, false) :: s.tests)
        (Code.check widths at_ no env {s with tests := (⟨8, a, b, r⟩, false) :: s.tests} rest k) with
    | none => simp [hy, hn] at h
    | some ns =>
    simp only [hy, hn, Option.bind_some, Option.some.injEq] at h
    subst h
    cases hv : (HaleIR.eval ρ p : Bool) with
    | true =>
      simp only [Source.execute, hv, ite_true]
      exact ihy env ρ {s with tests := (⟨8, a, b, r⟩, true) :: s.tests} rest k _
        (possible_some hy (next _ hv).taken) ok.append.1 (next _ hv) known
    | false =>
      simp only [Source.execute, hv, Bool.false_eq_true, ite_false]
      exact ihn env ρ {s with tests := (⟨8, a, b, r⟩, false) :: s.tests} rest k _
        (possible_some hn (next _ hv).taken) ok.append.2 (next _ hv) known

/-! ### The two sides together -/

/-- Where each parameter arrives. -/
def port (regs : List Nat) (p : Nat) : Nat := regs.getD p (1000 + p)

def start : Path := ⟨[], [], [], []⟩

/-- What is left to show of an entry: conditions on words. -/
def carries {s : Shape} (quiet : List Int) (regs : List Nat) (r : Routine s) (t : Tree) :
    Option (List Condition) :=
  Code.check s.widths (port regs) r.body (fun i => .arg (port regs (r.params.get i))) start none
    fun y left => t.check quiet (fun _ => none) 0 {left with cells := []} fun x right =>
      compare right.tests y left.cells x right.cells

/-- The arrays and scalars of a call, as the registers hold them. -/
structure Placed (regs : List Nat) (v : View) (reg : Nat → W) : Prop where
  base : ∀ p, v.base p = reg (port regs p)
  scalar : ∀ p, v.scalar p = reg (port regs p)

/-- Every run of the linked entry does what the source routine does. For
    every memory, every register at entry, whatever the runtime calls
    return and whatever they write outside the declared arrays, the
    source has a result, so none of its accesses is out of bounds. The
    entry touches nothing outside the arrays, returns the same word and
    leaves the same bytes in them. -/
def Carries {s : Shape} (quiet : List Int) (sp : Nat) (regs : List Nat) (r : Routine s)
    (t : Tree) : Prop :=
  ∀ (e : Env) (v : View) (m : Heap), Placed regs v e.reg →
    ∃ y after, r.run (view v) (codec v) m = some (y, after) ∧
      t.Meets (Declared s.widths v) quiet sp
        (fun x last => x = y ∧ Agree (Declared s.widths v) last after) e 0 (fun _ => 8) m

theorem carried {s : Shape} {quiet : List Int} {regs : List Nat} {r : Routine s} {t : Tree}
    {cs : List Condition} (h : carries quiet regs r t = some cs) (ok : Holds cs) (sp : Nat) :
    Carries quiet sp regs r t := by
  intro e v m placed
  have fresh : start.On (Declared s.widths v) e.reg m :=
    ⟨⟨trivial, rfl⟩, by simp [start], trivial, by simp [start]⟩
  obtain ⟨y, after, run, left, u, more, go, ok', on, ext, small, value, heap⟩ :=
    Code.check_execute s.widths (port regs) v placed.base r.body _
      (fun i => v.scalar (r.params.get i)) start none _ cs h ok fresh
      (fun i => ⟨rfl, (placed.scalar _).symm⟩)
  have on' : Path.On (Declared s.widths v) {left with cells := []} e.reg m :=
    ⟨⟨on.good.ordered, rfl⟩, on.tests, on.taken, on.places⟩
  refine ⟨y, after, run, ?_⟩
  refine (Tree.check_meets _ quiet sp m _ t _ 0 _ e (fun _ => 8) m more go ok' on'
    (fun _ _ => rfl) (by simp)).mono ?_
  intro x last ⟨final, near, right, u', cs', go', ok'', on'', ext', small', value', heap'⟩
  obtain ⟨same, memory⟩ := compare_word go' ok'' on''.taken m
  have eq₁ : right.word e.reg m u = y := (Path.word_keep ext' m small).trans value
  have eq₂ : right.word e.reg m u = x := same.trans value'
  have eq₃ : commit e.reg (oracle e.reg m right.reads) m left.cells = after := by
    rw [← heap]
    exact (commit_agree (oracle_agree ext' m) m on.good.cells).symm
  refine ⟨eq₂.symm.trans eq₁, ?_⟩
  rw [← eq₃, memory]
  intro a ha
  rw [near a ha, ← heap']
  rfl

/-- The check where the terms settle everything. -/
def settles {s : Shape} (quiet : List Int) (regs : List Nat) (r : Routine s) (t : Tree) : Bool :=
  match carries quiet regs r t with
  | some [] => true
  | _ => false

theorem settled_carries {s : Shape} {quiet : List Int} {regs : List Nat} {r : Routine s}
    {t : Tree} (h : settles quiet regs r t = true) (sp : Nat) : Carries quiet sp regs r t := by
  unfold settles at h
  split at h
  · rename_i eq; exact carried eq trivial sp
  · cases h

/-! ### The source side alone -/

/-- The routine has a result for every memory, every scalar and every
    address of its arrays. So each access it makes is in bounds. -/
def Returns {s : Shape} (r : Routine s) : Prop :=
  ∀ (v : View) (m : Heap), ∃ y after, r.run (view v) (codec v) m = some (y, after)

def inBounds {s : Shape} (r : Routine s) : Bool :=
  match Code.check s.widths (2 * ·) r.body (fun i => .arg (2 * r.params.get i + 1)) start none
    fun _ _ => some [] with
  | some [] => true
  | _ => false

theorem returns {s : Shape} {r : Routine s} (h : inBounds r = true) : Returns r := by
  intro v m
  unfold inBounds at h
  split at h
  · rename_i eq
    let reg : Nat → W := fun k => if k % 2 = 0 then v.base (k / 2) else v.scalar (k / 2)
    obtain ⟨y, after, run, _⟩ :=
      Code.check_execute (reg := reg) (m := m) s.widths (2 * ·) v (fun p => by simp [reg]) r.body _
        (fun i => v.scalar (r.params.get i)) start none _ [] eq trivial
        ⟨⟨trivial, rfl⟩, by simp [start], trivial, by simp [start]⟩
        (fun i => ⟨rfl, by
          change reg (2 * r.params.get i + 1) = _
          have a : (2 * r.params.get i + 1) % 2 ≠ 0 := by omega
          have b : (2 * r.params.get i + 1) / 2 = r.params.get i := by omega
          simp only [reg, a, ite_false, b]⟩)
    exact ⟨y, after, run⟩
  · cases h

end HaleTrace.Arrays
