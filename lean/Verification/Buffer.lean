/- Immutable parameter reads. The host chooses a word decoder for
   exactly eight bytes. Bounds and ownership are independent of byte
   order, allocation identity, and any particular target ABI. -/
namespace HaleIR.Buffer
open HaleCore HaleCore.Ownership

abbrev W := BitVec 64
abbrev Memory := Address → BitVec 8
abbrev Access := Nat × Option Nat

structure Load where
  port : Nat
  index : Expr 0 .word
  slot : Nat

structure Shape where
  widths : List (Option Nat)
  reads : List Access
  loads : List Load

def Load.subscript (r : Load) : Int :=
  (eval (fun i => Fin.elim0 i) r.index : W).toInt

def Load.resolved (s : Shape) (r : Load) : Bool :=
  decide (0 ≤ r.subscript ∧ s.reads[r.slot]? = some (r.port, some r.subscript.toNat))

def Shape.valid (s : Shape) : Bool :=
  (s.loads.all (Load.resolved s)) &&
  s.reads.all fun (p, j) => match s.widths[p]?, j with
    | some none, none => true
    | some (some n), some k => decide (k < n)
    | _, _ => false

structure View where
  base : Nat → Address
  allocation : Nat → Allocation
  scalar : Nat → W
  decode : (Fin 8 → BitVec 8) → W

def View.addr (v : View) (p j : Nat) : Address :=
  v.base p + BitVec.ofNat 64 (8*j)

def View.load (v : View) (m : Memory) : Access → W
  | (p, none) => v.scalar p
  | (p, some j) => v.decode (fun k => m (v.addr p j + BitVec.ofNat 64 k.val))

def inputs (s : Shape) (v : View) (m : Memory) : Inputs s.reads.length :=
  fun i => v.load m (s.reads.get i)

/-- Ownership is tested at the instant of invocation. Read-only views
may alias. A borrowed allocation also requires a recorded loan. -/
def Layout (s : Shape) (v : View) (P : Prog) (c : Config) (heap : Bytes)
    (loans : Loans) (i : Instance) : Prop :=
  ∀ p n, s.widths[p]? = some (some n) →
    Permission P c loans i (v.allocation p) ∧
    ∀ j, j < n → WordAt heap (v.addr p j) ⟨v.allocation p, j⟩

variable {s : Shape} {v : View} {P : Prog} {c : Config} {heap : Bytes}
    {loans : Loans} {i : Instance} {p j : Nat}

theorem inRange (ok : s.valid = true) (read : (p, some j) ∈ s.reads) :
    ∃ n, s.widths[p]? = some (some n) ∧ j < n := by
  simp only [Shape.valid, Bool.and_eq_true] at ok
  have h := List.all_eq_true.mp ok.2 _ read
  cases e : s.widths[p]? with
  | none => simp [e] at h
  | some n =>
    cases n with
    | none => simp [e] at h
    | some n => exact ⟨n, rfl, by simpa [e] using h⟩

/-- Each index expression is checked against the particular input slot
used by the value proof, including repeated and discarded reads. -/
theorem loaded (ok : s.valid = true) {r : Load} (hit : r ∈ s.loads) :
    0 ≤ r.subscript ∧
    s.reads[r.slot]? = some (r.port, some r.subscript.toNat) ∧
    ∃ n, s.widths[r.port]? = some (some n) ∧ r.subscript.toNat < n := by
  have check := ok
  simp only [Shape.valid, Bool.and_eq_true] at check
  have resolved := List.all_eq_true.mp check.1 r hit
  unfold Load.resolved at resolved
  obtain ⟨le, slot⟩ := of_decide_eq_true resolved
  exact ⟨le, slot, inRange ok (List.mem_of_getElem? slot)⟩

def Bounded (s : Shape) (r : Load) : Prop :=
  0 ≤ r.subscript ∧ s.reads[r.slot]? = some (r.port, some r.subscript.toNat) ∧
    ∃ n, s.widths[r.port]? = some (some n) ∧ r.subscript.toNat < n ∧
      ∀ byte : Nat, byte < 8 → 8 * r.subscript.toNat + byte < 8 * n

theorem bounded (ok : s.valid = true) {r : Load} (hit : r ∈ s.loads) : Bounded s r := by
  obtain ⟨le, slot, n, decl, lt⟩ := loaded ok hit
  exact ⟨le, slot, n, decl, lt, fun byte h => by omega⟩

/-- Every selected word is in bounds and every one of its bytes
belongs to a live allocation reachable by the holder. A private
allocation may only be accessed by its owning instance. -/
def Safe (s : Shape) : Prop :=
  s.valid = true ∧ (∀ r ∈ s.loads, Bounded s r) ∧
  ∀ p j, (p, some j) ∈ s.reads →
    (∃ n, s.widths[p]? = some (some n) ∧ j < n) ∧
    ∀ v P c heap loans i, Layout s v P c heap loans i →
      Live c (v.allocation p).arena ∧
      (Private loans (v.allocation p) → i = (v.allocation p).arena.inst) ∧
      ∀ k : Address, k < 8 → Reaches P c heap loans i (v.addr p j + k)

theorem checked (ok : s.valid = true) : Safe s := by
  refine ⟨ok, fun _ => bounded ok, fun p j read => ⟨inRange ok read, ?_⟩⟩
  intro v P c heap loans i l
  obtain ⟨n, arg, lt⟩ := inRange ok read
  obtain ⟨permitted, atWord⟩ := l p n arg
  exact ⟨arena_lifetime permitted.handle,
    fun closed => permitted.grant.resolve_right (closed _),
    fun k hk => ⟨_, _, atWord j lt k hk, permitted⟩⟩

/-- Evaluate the selected source body. Rejected accesses have no
successful transition. The supported instruction set has no stores. -/
def run (s : Shape) (e : Expr s.reads.length .word) (v : View) (m : Memory) :
    Option (W × Memory) :=
  if s.valid then some (eval (inputs s v m) e, m) else none

def Ensures (s : Shape) (e : Expr s.reads.length .word) (post : W → Prop) : Prop :=
  Safe s ∧ ∀ v m, ∃ x, run s e v m = some (x, m) ∧ post x

theorem ensures {e : Expr s.reads.length .word} {post : W → Prop} (ok : Safe s)
    (value : ∀ ρ, post (eval ρ e)) : Ensures s e post :=
  ⟨ok, fun v m => ⟨_, by simp only [run, ok.1, ↓reduceIte], value (inputs s v m)⟩⟩

end HaleIR.Buffer
