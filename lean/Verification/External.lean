/- Calls are related only by their observed result, failure and
   changes to memory. No implementation or instruction order occurs in
   the contract. An unknown caller can satisfy the frame condition
   without establishing any accuracy claim. -/
namespace HaleIR.Buffer
open HaleCore HaleCore.Ownership

inductive Outcome where
  | returned (x : W)
  | failed (reason : W)

def Error (x : W) (out : Outcome) (lo hi : Int) : Prop :=
  ∀ y, out = .returned y → lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ hi

def Frame (s : Shape) (v : View) (heap : Bytes) (before after : Memory) : Prop :=
  ∃ allowed, Writes (Within heap allowed) before after ∧
    ∀ p n, s.widths[p]? = some (some n) → ¬ allowed (v.allocation p)

/-- A failure may leave output or scratch memory changed. No byte of
any input allocation may be affected, including unobserved elements. -/
def Preserved (s : Shape) (v : View) (before after : Memory) : Prop :=
  ∀ p n, s.widths[p]? = some (some n) → ∀ j, j < n →
    ∀ k : Address, k < 8 → after (v.addr p j + k) = before (v.addr p j + k)

variable {s : Shape} {v : View} {P : Prog} {c : Config} {heap : Bytes}
    {loans : Loans} {i : Instance} {before after : Memory}

theorem Layout.keeps (l : Layout s v P c heap loans i)
    (h : Frame s v heap before after) : Preserved s v before after := by
  obtain ⟨_, writes, excluded⟩ := h
  intro p n arg j bound
  exact writes.protect ((l p n arg).2 j bound) (excluded p n arg)

theorem Preserved.agree (same : Preserved s v before after) (ok : Safe s) :
    inputs s v after = inputs s v before := by
  funext k
  unfold inputs
  have hit := List.get_mem s.reads k
  generalize s.reads.get k = cell at *
  rcases cell with ⟨p, _ | j⟩
  · rfl
  · obtain ⟨n, arg, lt⟩ := inRange ok.1 hit
    apply congrArg v.decode
    funext b
    apply same p n arg j lt
    have bound := b.isLt
    bv_omega

/-- A host can discharge the write contract with a single output
element. Input and output may occupy the same arena but no input
allocation can be used as output. -/
structure Output where
  base : Address
  allocation : Allocation
  length : Nat
  index : Nat

def Output.addr (d : Output) : Address := d.base + BitVec.ofNat 64 (8*d.index)

def Output.word (d : Output) (v : View) (after : Memory) : W :=
  v.decode (fun k => after (d.addr + BitVec.ofNat 64 k.val))

structure Store (s : Shape) (v : View) (P : Prog) (c : Config) (heap : Bytes)
    (loans : Loans) (i : Instance) (d : Output) (before after : Memory) : Prop where
  inBounds : d.index < d.length
  allocated : WordAt heap d.addr ⟨d.allocation, d.index⟩
  granted : Permission P c loans i d.allocation
  privateOutput : Private loans d.allocation
  separate : ∀ p n, s.widths[p]? = some (some n) → v.allocation p ≠ d.allocation
  writes : Writes (fun a => ∃ k : Address, k < 8 ∧ d.addr + k = a) before after

variable {d : Output}

theorem Store.frame (out : Store s v P c heap loans i d before after) :
    Frame s v heap before after := by
  refine ⟨fun a => a = d.allocation, ?_, out.separate⟩
  intro a changed
  obtain ⟨k, hk, rfl⟩ := out.writes _ changed
  exact ⟨_, _, out.allocated k hk, rfl⟩

def Stored (s : Shape) : Prop :=
  ∀ v P c heap loans i d before after, Layout s v P c heap loans i →
    Store s v P c heap loans i d before after →
    (∀ k : Nat, k < 8 → 8*d.index+k < 8*d.length) ∧
    Live c d.allocation.arena ∧ i = d.allocation.arena.inst ∧
    Preserved s v before after ∧ inputs s v after = inputs s v before

theorem stored (ok : Safe s) : Stored s := by
  intro v P c heap loans i d before after l out
  have kept := l.keeps out.frame
  have bound := out.inBounds
  exact ⟨fun k hk => by omega, arena_lifetime out.granted.handle,
    out.granted.grant.resolve_right (out.privateOutput _), kept, kept.agree ok⟩

/-- A device may fail, or return a value within its own signed error
interval relative to the second computation. This says nothing about
its writes. The frame theorem applies even on failure. -/
def Transfer (s : Shape) (reference approx : Expr s.reads.length .word)
    (lo hi : Int) : Prop :=
  Safe s ∧ Stored s ∧
  (∀ ρ, lo ≤ (eval ρ reference : W).toInt - (eval ρ approx : W).toInt ∧
        (eval ρ reference : W).toInt - (eval ρ approx : W).toInt ≤ hi) ∧
  (∀ v before out a b, Error (eval (inputs s v before) approx) out a b →
    Error (eval (inputs s v before) reference) out (lo+a) (hi+b)) ∧
  (∀ v P c heap loans i before after, Layout s v P c heap loans i →
    Frame s v heap before after → Preserved s v before after ∧
    inputs s v after = inputs s v before ∧
    ∃ y, run s approx v after = some (y, after) ∧
      lo ≤ (eval (inputs s v before) reference : W).toInt - y.toInt ∧
      (eval (inputs s v before) reference : W).toInt - y.toInt ≤ hi)

theorem compose {reference approx : Expr s.reads.length .word} {lo hi : Int}
    (ok : Safe s)
    (bound : ∀ ρ, lo ≤ (eval ρ reference : W).toInt - (eval ρ approx : W).toInt ∧
        (eval ρ reference : W).toInt - (eval ρ approx : W).toInt ≤ hi) :
    Transfer s reference approx lo hi := by
  refine ⟨ok, stored ok, bound, ?_, ?_⟩
  · intro v m out a b err y ret
    have approxBound := err y ret
    have refBound := bound (inputs s v m)
    omega
  · intro v P c heap loans i before after l h
    have kept := l.keeps h
    have same := kept.agree ok
    refine ⟨kept, same, eval (inputs s v before) approx, ?_, bound _⟩
    simp only [run, ok.1, ↓reduceIte, same]

end HaleIR.Buffer
