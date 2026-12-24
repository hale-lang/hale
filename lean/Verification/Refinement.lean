/- Execution of the typed expression fragment of the application model.
   Every input is a word, indexed by a position in the signature. Only a
   Boolean expression can guard a branch. The meaning of a recurrence is
   iteration, independent of the compiler's arithmetic normalization. -/
namespace HaleIR
open HaleCore

inductive Ty where
  | word
  | flag

abbrev Ty.denote : Ty → Type
  | .word => BitVec 64
  | .flag => Bool

inductive Expr (n : Nat) : Ty → Type where
  | lit (x : BitVec 64) : Expr n .word
  | arg (i : Fin n) : Expr n .word
  | neg (x : Expr n .word) : Expr n .word
  | add (x y : Expr n .word) : Expr n .word
  | sub (x y : Expr n .word) : Expr n .word
  | mul (x y : Expr n .word) : Expr n .word
  | band (x y : Expr n .word) : Expr n .word
  | bor (x y : Expr n .word) : Expr n .word
  | bxor (x y : Expr n .word) : Expr n .word
  | shl (x : Expr n .word) (amount : Fin 64) : Expr n .word
  | shr (x : Expr n .word) (amount : Fin 64) : Expr n .word
  | choose (p : Expr n .flag) (yes no : Expr n .word) : Expr n .word
  | repeatAdd (count rate initial : Expr n .word) : Expr n .word
  | flag (b : Bool) : Expr n .flag
  | eq (x y : Expr n .word) : Expr n .flag
  | lt (x y : Expr n .word) : Expr n .flag
  | le (x y : Expr n .word) : Expr n .flag
  | negated (p : Expr n .flag) : Expr n .flag
  | both (p q : Expr n .flag) : Expr n .flag
  | either (p q : Expr n .flag) : Expr n .flag

abbrev Inputs (n : Nat) := Fin n → BitVec 64

def eval {n : Nat} (ρ : Inputs n) : {t : Ty} → Expr n t → t.denote
  | _, .lit x => x
  | _, .arg i => ρ i
  | _, .neg x => -(eval ρ x : BitVec 64)
  | _, .add x y => (eval ρ x : BitVec 64) + eval ρ y
  | _, .sub x y => (eval ρ x : BitVec 64) - eval ρ y
  | _, .mul x y => (eval ρ x : BitVec 64) * eval ρ y
  | _, .band x y => (eval ρ x : BitVec 64) &&& eval ρ y
  | _, .bor x y => (eval ρ x : BitVec 64) ||| eval ρ y
  | _, .bxor x y => (eval ρ x : BitVec 64) ^^^ eval ρ y
  | _, .shl x k => (eval ρ x : BitVec 64) <<< k.val
  | _, .shr x k => (eval ρ x : BitVec 64) >>> k.val
  | _, .choose p x y => if (eval ρ p : Bool) then eval ρ x else eval ρ y
  | _, .repeatAdd k x s => HaleControl.repeatAdd (eval ρ k) (eval ρ x) (eval ρ s)
  | _, .flag b => b
  | _, .eq x y => decide ((eval ρ x : BitVec 64) = eval ρ y)
  | _, .lt x y => decide ((eval ρ x : BitVec 64).toInt < (eval ρ y : BitVec 64).toInt)
  | _, .le x y => decide ((eval ρ x : BitVec 64).toInt ≤ (eval ρ y : BitVec 64).toInt)
  | _, .negated p => !(eval ρ p : Bool)
  | _, .both p q => (eval ρ p : Bool) && eval ρ q
  | _, .either p q => (eval ρ p : Bool) || eval ρ q

/-- A choice on a comparison, written with the comparison as its
    condition. A source function's `if` is written so, and unfolding a
    model with these first makes the two the same text however deep
    the choices nest. -/
theorem eval_choose_lt {n : Nat} (ρ : Inputs n) (a b x y : Expr n .word) :
    eval ρ (.choose (.lt a b) x y) =
      if (eval ρ a : BitVec 64).toInt < (eval ρ b : BitVec 64).toInt then eval ρ x else eval ρ y := by
  simp [eval]

theorem eval_choose_le {n : Nat} (ρ : Inputs n) (a b x y : Expr n .word) :
    eval ρ (.choose (.le a b) x y) =
      if (eval ρ a : BitVec 64).toInt ≤ (eval ρ b : BitVec 64).toInt then eval ρ x else eval ρ y := by
  simp [eval]

theorem eval_choose_eq {n : Nat} (ρ : Inputs n) (a b x y : Expr n .word) :
    eval ρ (.choose (.eq a b) x y) =
      if (eval ρ a : BitVec 64) = eval ρ b then eval ρ x else eval ρ y := by
  simp [eval]

structure Body (n : Nat) where
  fn : Fn
  code : Expr n .word

/-- The reference defines the allowed result for every input. Membership
is read from the application model, so dropping a member cannot prove the law. -/
def Refines {n : Nat} (m : Model) (g : Group) (spec : Body n) (entries : List (Body n)) : Prop :=
  m.groupFns g ≠ [] ∧ ∀ f ∈ m.groupFns g,
    ∃ e ∈ entries, e.fn = f ∧ ∀ ρ, eval ρ e.code = eval ρ spec.code

/-- Pointwise equality is sufficient here because execution is total and
deterministic. Store and communication observations need separate relations. -/
def Agree {n : Nat} (spec : Body n) : List (Body n) → Prop
  | [] => True
  | e :: es => (∀ ρ, eval ρ e.code = eval ρ spec.code) ∧ Agree spec es

theorem checked {n : Nat} {m : Model} {g : Group} {spec : Body n} {entries : List (Body n)}
    (members : m.groupFns g ≠ [] ∧ entries.map Body.fn = m.groupFns g)
    (ok : Agree spec entries) : Refines m g spec entries := by
  refine ⟨members.1, ?_⟩
  intro f hf
  rw [← members.2] at hf
  obtain ⟨e, he, eq⟩ := List.mem_map.mp hf
  refine ⟨e, he, eq, ?_⟩
  clear members hf
  induction entries with
  | nil => contradiction
  | cons x xs ih =>
    rcases List.mem_cons.mp he with rfl | rest
    · exact ok.1
    · exact ih ok.2 rest

/-- Bind a callee's positional inputs to pure caller expressions. -/
def subst {n k : Nat} (args : Fin n → Expr k .word) : {t : Ty} → Expr n t → Expr k t
  | _, .lit x => .lit x
  | _, .arg i => args i
  | _, .neg x => .neg (subst args x)
  | _, .add x y => .add (subst args x) (subst args y)
  | _, .sub x y => .sub (subst args x) (subst args y)
  | _, .mul x y => .mul (subst args x) (subst args y)
  | _, .band x y => .band (subst args x) (subst args y)
  | _, .bor x y => .bor (subst args x) (subst args y)
  | _, .bxor x y => .bxor (subst args x) (subst args y)
  | _, .shl x k => .shl (subst args x) k
  | _, .shr x k => .shr (subst args x) k
  | _, .choose p x y => .choose (subst args p) (subst args x) (subst args y)
  | _, .repeatAdd c x s => .repeatAdd (subst args c) (subst args x) (subst args s)
  | _, .flag b => .flag b
  | _, .eq x y => .eq (subst args x) (subst args y)
  | _, .lt x y => .lt (subst args x) (subst args y)
  | _, .le x y => .le (subst args x) (subst args y)
  | _, .negated p => .negated (subst args p)
  | _, .both p q => .both (subst args p) (subst args q)
  | _, .either p q => .either (subst args p) (subst args q)

/-- Substitution in the typed model preserves the result of evaluating
the actual arguments first. No statement about effectful calls follows. -/
theorem eval_subst {n k : Nat} {t : Ty} (args : Fin n → Expr k .word)
    (ρ : Inputs k) (body : Expr n t) :
    eval ρ (subst args body) = eval (fun i => eval ρ (args i)) body := by
  induction body <;> simp_all only [subst, eval]

/-- A proved refinement can be used at any pure call site of a member. -/
theorem Refines.at_call {n k : Nat} {m : Model} {g : Group} {spec : Body n}
    {entries : List (Body n)} (h : Refines m g spec entries) {f : Fn}
    (hf : f ∈ m.groupFns g) (args : Fin n → Expr k .word) :
    ∃ e ∈ entries, e.fn = f ∧ ∀ ρ, eval ρ (subst args e.code) = eval ρ (subst args spec.code) := by
  obtain ⟨e, he, eq, agree⟩ := h.2 f hf
  exact ⟨e, he, eq, fun ρ => by rw [eval_subst, eval_subst, agree]⟩

/-- Behavioral refinement on shared inputs. Effects, post-state or
failure can be in either outcome type. The observation must say which
of them matter and how two outcomes relate. -/
def RefinesBy {Input Implementation Specification : Type}
    (pre : Input → Prop) (observe : Input → Implementation → Specification → Prop)
    (implementation : Input → Implementation) (specification : Input → Specification) : Prop :=
  ∀ x, pre x → observe x (implementation x) (specification x)

theorem RefinesBy.compose {I A B C : Type} {p : I → Prop}
    {r : I → A → B → Prop} {s : I → B → C → Prop} {t : I → A → C → Prop}
    {a : I → A} {b : I → B} {c : I → C}
    (ab : RefinesBy p r a b) (bc : RefinesBy p s b c)
    (step : ∀ i x y z, p i → r i x y → s i y z → t i x z) : RefinesBy p t a c :=
  fun i hi => step i _ _ _ hi (ab i hi) (bc i hi)

theorem RefinesBy.restrict {I A B : Type} {p q : I → Prop}
    {r : I → A → B → Prop} {a : I → A} {b : I → B}
    (h : RefinesBy p r a b) (weaken : ∀ i, q i → p i) : RefinesBy q r a b :=
  fun i hi => h i (weaken i hi)

/-- A total method must produce the entire observed outcome on each call.
The input contains the entry state and explicit arguments. A missing
answer cannot witness agreement, even for a unit result. -/
def ReturnsStep {S A O : Type} (run : S → A → Option O) (step : S → A → O) : Prop :=
  RefinesBy (fun _ : S × A => True) (fun _ actual expected => actual = some expected)
    (fun i => run i.1 i.2) (fun i => step i.1 i.2)

theorem ReturnsStep.at_call {S A O : Type} {run : S → A → Option O} {step : S → A → O}
    (h : ReturnsStep run step) (s : S) (a : A) :
    run s a = some (step s a) := h (s, a) True.intro

/-- Compare the complete returned value, including all constructors and
their payloads. The implementation and specification may use distinct
internal data structures. -/
def SameResult {I O : Type} (a b : I → O) : Prop :=
  RefinesBy (fun _ => True) (fun _ x y => x = y) a b

/-- The special case of one signed word, for all inputs. -/
def SameWord {I : Type} (a b : I → BitVec 64) : Prop := SameResult a b

/-- Emitting an element is safe only when the remaining word is
nonzero. The inequality is on natural counts, so wrapping a subtraction
cannot supply a size bound. -/
theorem boundStep {n : BitVec 64} {k : Nat} (pos : n ≠ 0#64)
    (tail : k ≤ (n - 1#64).toNat) : k + 1 ≤ n.toNat := by
  have nz : n.toNat ≠ 0 := by simpa [BitVec.toNat_eq] using pos
  have h : 1#64 ≤ n := by
    rw [BitVec.le_def]
    change 1 ≤ n.toNat
    omega
  rw [BitVec.toNat_sub_of_le h] at tail
  change k ≤ n.toNat - 1 at tail
  omega

theorem SameWord.at_input {I : Type} {a b : I → BitVec 64}
    (h : SameWord a b) (x : I) : a x = b x := h x True.intro

/-- Command observation after the target adapter decodes its output.
A non-returning or failed entry must not decode to a successful exit. -/
def PrintsWord {I O : Type} (stdout : O → String) (status : O → Option Int)
    (pre : I → Prop) (run : I → O) (value : I → BitVec 64) : Prop :=
  RefinesBy pre (fun _ o w =>
    stdout o = toString w.toInt ++ "\n" ∧ status o = some 0) run value

/-- Transport a separately established command behavior. Equality of
returned words alone supplies no evidence of output or termination. -/
theorem PrintsWord.transfer {I O : Type} {stdout : O → String} {status : O → Option Int}
    {pre : I → Prop} {run : I → O} {a b : I → BitVec 64}
    (linked : PrintsWord stdout status pre run a) (h : SameWord a b) :
    PrintsWord stdout status pre run b := by
  intro i hi
  rw [← h.at_input i]
  exact linked i hi

structure Entry (I O : Type) where
  fn : Fn
  run : I → O

def MembersAgree {I O : Type} (spec : Entry I O) : List (Entry I O) → Prop
  | [] => True
  | f :: fs => SameResult f.run spec.run ∧ MembersAgree spec fs

-- Construct group agreement without reducing the functions in entries
-- while converting the projections of a concrete list.
theorem MembersAgree.cons {I O : Type} {a b : I → O} {i j : Fn}
    {tail : List (Entry I O)} (h : SameResult a b)
    (rest : MembersAgree ⟨j, b⟩ tail) : MembersAgree ⟨j, b⟩ (⟨i, a⟩ :: tail) :=
  And.intro h rest

theorem MembersAgree.nil {I O : Type} {entry : Entry I O} :
    MembersAgree entry [] := trivial

def ReturnsLike {I O : Type} (m : Model) (g : Group) (spec : Entry I O)
    (entries : List (Entry I O)) : Prop :=
  m.groupFns g ≠ [] ∧ entries.map Entry.fn = m.groupFns g ∧ MembersAgree spec entries

theorem ReturnsLike.member {I O : Type} {m : Model} {g : Group} {spec : Entry I O}
    {entries : List (Entry I O)} (h : ReturnsLike m g spec entries) {f : Fn}
    (member : f ∈ m.groupFns g) :
    ∃ e ∈ entries, e.fn = f ∧ SameResult e.run spec.run := by
  rcases h with ⟨_, ids, eq⟩
  rw [← ids] at member
  obtain ⟨e, he, hf⟩ := List.mem_map.mp member
  refine ⟨e, he, hf, ?_⟩
  clear ids member hf
  induction entries with
  | nil => contradiction
  | cons x xs ih =>
    rcases List.mem_cons.mp he with rfl | rest
    · exact eq.1
    · exact ih eq.2 rest

theorem Refines.sameWord {n : Nat} {m : Model} {g : Group} {spec : Body n}
    {entries : List (Body n)} (h : Refines m g spec entries) {f : Fn}
    (member : f ∈ m.groupFns g) :
    ∃ e ∈ entries, e.fn = f ∧ SameWord (fun ρ => eval ρ e.code) (fun ρ => eval ρ spec.code) := by
  obtain ⟨e, he, hf, eq⟩ := h.2 f member
  exact ⟨e, he, hf, fun ρ _ => eq ρ⟩

abbrev Ty.propDenote : Ty → Type
  | .word => BitVec 64
  | .flag => PSigma (fun P : Prop => Decidable P)

def evalProp {n : Nat} (ρ : Inputs n) : {t : Ty} → Expr n t → t.propDenote
  | _, .lit x => x
  | _, .arg i => ρ i
  | _, .neg x => -(evalProp ρ x : BitVec 64)
  | _, .add x y => (evalProp ρ x : BitVec 64) + evalProp ρ y
  | _, .sub x y => (evalProp ρ x : BitVec 64) - evalProp ρ y
  | _, .mul x y => (evalProp ρ x : BitVec 64) * evalProp ρ y
  | _, .band x y => (evalProp ρ x : BitVec 64) &&& evalProp ρ y
  | _, .bor x y => (evalProp ρ x : BitVec 64) ||| evalProp ρ y
  | _, .bxor x y => (evalProp ρ x : BitVec 64) ^^^ evalProp ρ y
  | _, .shl x k => (evalProp ρ x : BitVec 64) <<< k.val
  | _, .shr x k => (evalProp ρ x : BitVec 64) >>> k.val
  | _, .choose p x y =>
    let gp := evalProp ρ p
    @ite (BitVec 64) gp.1 gp.2 (evalProp ρ x) (evalProp ρ y)
  | _, .repeatAdd k x s =>
    HaleControl.repeatAdd (evalProp ρ k) (evalProp ρ x) (evalProp ρ s)
  | _, .flag true => ⟨True, instDecidableTrue⟩
  | _, .flag false => ⟨False, instDecidableFalse⟩
  | _, .eq x y =>
    let vx : BitVec 64 := evalProp ρ x
    let vy : BitVec 64 := evalProp ρ y
    ⟨vx = vy, inferInstance⟩
  | _, .lt x y =>
    let vx : BitVec 64 := evalProp ρ x
    let vy : BitVec 64 := evalProp ρ y
    ⟨vx.toInt < vy.toInt, inferInstance⟩
  | _, .le x y =>
    let vx : BitVec 64 := evalProp ρ x
    let vy : BitVec 64 := evalProp ρ y
    ⟨vx.toInt ≤ vy.toInt, inferInstance⟩
  | _, .negated p =>
    let gp := evalProp ρ p
    ⟨¬ gp.1, @instDecidableNot gp.1 gp.2⟩
  | _, .both p q =>
    let gp := evalProp ρ p
    let gq := evalProp ρ q
    ⟨gp.1 ∧ gq.1, @instDecidableAnd gp.1 gq.1 gp.2 gq.2⟩
  | _, .either p q =>
    let gp := evalProp ρ p
    let gq := evalProp ρ q
    ⟨gp.1 ∨ gq.1, @instDecidableOr gp.1 gq.1 gp.2 gq.2⟩

def Ty.equiv : {t : Ty} → t.denote → t.propDenote → Prop
  | .word, a, b => a = b
  | .flag, b, g => (b = true) ↔ g.1

theorem eval_if_congr {α : Type} {b : Bool} {P : Prop} {x1 x2 y1 y2 : α}
    (hp : (b = true) ↔ P) (d2 : Decidable P) (hx : x1 = x2) (hy : y1 = y2) :
    (if b = true then x1 else y1) = @ite α P d2 x2 y2 := by
  cases b <;> cases d2 with
  | isFalse h => first | exact hy | exact False.elim (h (hp.mp rfl))
  | isTrue h => first | exact hx | exact False.elim (Bool.noConfusion (hp.mpr h))

theorem eval_equiv {n : Nat} (ρ : Inputs n) :
    {t : Ty} → (e : Expr n t) → Ty.equiv (eval ρ e) (evalProp ρ e)
  | _, .lit _ => rfl
  | _, .arg _ => rfl
  | _, .neg x => congrArg (fun v : BitVec 64 => -v) (eval_equiv ρ x)
  | _, .add x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    change eval ρ x + eval ρ y = evalProp ρ x + evalProp ρ y
    rw [hx, hy]
  | _, .sub x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    change eval ρ x - eval ρ y = evalProp ρ x - evalProp ρ y
    rw [hx, hy]
  | _, .mul x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    change eval ρ x * eval ρ y = evalProp ρ x * evalProp ρ y
    rw [hx, hy]
  | _, .band x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    change eval ρ x &&& eval ρ y = evalProp ρ x &&& evalProp ρ y
    rw [hx, hy]
  | _, .bor x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    change eval ρ x ||| eval ρ y = evalProp ρ x ||| evalProp ρ y
    rw [hx, hy]
  | _, .bxor x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    change eval ρ x ^^^ eval ρ y = evalProp ρ x ^^^ evalProp ρ y
    rw [hx, hy]
  | _, .shl x k => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    change eval ρ x <<< k.val = evalProp ρ x <<< k.val
    rw [hx]
  | _, .shr x k => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    change eval ρ x >>> k.val = evalProp ρ x >>> k.val
    rw [hx]
  | _, .choose p x y =>
    eval_if_congr (eval_equiv ρ p) (evalProp ρ p).2 (eval_equiv ρ x) (eval_equiv ρ y)
  | _, .repeatAdd k x s => by
    have hk : eval ρ k = evalProp ρ k := eval_equiv ρ k
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hs : eval ρ s = evalProp ρ s := eval_equiv ρ s
    change HaleControl.repeatAdd (eval ρ k) (eval ρ x) (eval ρ s) =
      HaleControl.repeatAdd (evalProp ρ k) (evalProp ρ x) (evalProp ρ s)
    rw [hk, hx, hs]
  | _, .flag true => ⟨fun _ => True.intro, fun _ => rfl⟩
  | _, .flag false => ⟨fun h => Bool.noConfusion h, False.elim⟩
  | _, .eq x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    simp only [Ty.equiv, eval, evalProp, hx, hy, decide_eq_true_iff]
  | _, .lt x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    simp only [Ty.equiv, eval, evalProp, hx, hy, decide_eq_true_iff]
  | _, .le x y => by
    have hx : eval ρ x = evalProp ρ x := eval_equiv ρ x
    have hy : eval ρ y = evalProp ρ y := eval_equiv ρ y
    simp only [Ty.equiv, eval, evalProp, hx, hy, decide_eq_true_iff]
  | _, .negated p => by
    have hp : (eval ρ p = true) ↔ (evalProp ρ p).1 := eval_equiv ρ p
    change ((!(eval ρ p : Bool)) = true) ↔ ¬ (evalProp ρ p).1
    cases hb : (eval ρ p : Bool) with
    | true =>
      rw [hb] at hp
      exact ⟨fun hc => Bool.noConfusion hc, fun hn => False.elim (hn (hp.mp rfl))⟩
    | false =>
      rw [hb] at hp
      exact ⟨fun _ h => Bool.noConfusion (hp.mpr h), fun _ => rfl⟩
  | _, .both p q =>
    Iff.trans (iff_of_eq (Bool.and_eq_true _ _)) (and_congr (eval_equiv ρ p) (eval_equiv ρ q))
  | _, .either p q =>
    Iff.trans (iff_of_eq (Bool.or_eq_true _ _)) (or_congr (eval_equiv ρ p) (eval_equiv ρ q))

theorem eval_eq_evalProp {n : Nat} (ρ : Inputs n) (e : Expr n .word) :
    eval ρ e = evalProp ρ e := eval_equiv ρ e

theorem pred_evalProp {n : Nat} {ρ : Inputs n} {a : Expr n .word} {P : BitVec 64 → Prop}
    (h : P (evalProp ρ a)) : P (eval ρ a) := by
  rw [eval_eq_evalProp ρ a]
  exact h

theorem diff_evalProp {n : Nat} {ρ : Inputs n} {a b : Expr n .word} {lo hi : Int}
    (h : lo ≤ (evalProp ρ a).toInt - (evalProp ρ b).toInt ∧
         (evalProp ρ a).toInt - (evalProp ρ b).toInt ≤ hi) :
    lo ≤ (eval ρ a).toInt - (eval ρ b).toInt ∧
    (eval ρ a).toInt - (eval ρ b).toInt ≤ hi := by
  rw [eval_eq_evalProp ρ a, eval_eq_evalProp ρ b]
  exact h

theorem range_evalProp {n : Nat} {ρ : Inputs n} {a : Expr n .word} {lo hi : Int}
    (h : lo ≤ (evalProp ρ a).toInt ∧ (evalProp ρ a).toInt ≤ hi) :
    lo ≤ (eval ρ a).toInt ∧ (eval ρ a).toInt ≤ hi := by
  rw [eval_eq_evalProp ρ a]
  exact h

theorem eq_evalProp {n : Nat} {ρ : Inputs n} {a b : Expr n .word}
    (h : evalProp ρ a = evalProp ρ b) :
    eval ρ a = eval ρ b := by
  rw [eval_eq_evalProp ρ a, eval_eq_evalProp ρ b]
  exact h

end HaleIR
