/- A caller can consume a bounded sequence under an explicit byte ABI.
   The heap, replacement and disjointness operations are shared with the
   linked code proofs. This contract does not execute a target store. -/
namespace HaleIR.Structural.Output
open HaleMemory

/-- Retain the entire terminal, including any error or trailing payload.
    Decomposing a result into words and a terminal must be lossless. -/
structure View (A : Type) where
  span : A → Nat
  words : A → List (BitVec 64)
  terminal : A → A
  cons : BitVec 64 → A → A
  length : ∀ x, (words x).length = span x
  ends : ∀ x, span (terminal x) = 0
  recover : ∀ x, (words x).foldr cons (terminal x) = x

/-- The caller offers the whole unsigned budget at a byte offset.
    The last byte may be at the last address. No one-past pointer is used. -/
def Fits (bits : Nat) (buffer : Span) (offset room : Nat) : Prop :=
  buffer.stop ≤ 2^bits ∧ buffer.start + offset < 2^bits ∧
  room < 2^bits ∧ offset + room ≤ buffer.size

instance (bits : Nat) (b : Span) (off n : Nat) : Decidable (Fits bits b off n) := by
  unfold Fits
  infer_instance

def Exact (xs : List (BitVec 64)) : Prop := ∀ x ∈ xs, x.toNat < 256

-- Select the list traversal explicitly. Deciding a forall over
-- BitVec 64 by exhaustive enumeration would visit 2^64 values.
instance (xs : List (BitVec 64)) : Decidable (Exact xs) :=
  List.decidableBAll (fun x : BitVec 64 => x.toNat < 256) xs

def update (m : Bytes) (dst : Nat) (xs : List (BitVec 64)) : Bytes :=
  replace m ⟨dst, xs.length⟩ (fun i => BitVec.ofNat 8 (xs[i]?.getD 0).toNat)

def address (bits start off i : Nat) : BitVec bits :=
  BitVec.ofNat bits start + BitVec.ofNat bits off + BitVec.ofNat bits i

def readBack (m : Bytes) (dst n : Nat) : List (BitVec 64) :=
  List.ofFn fun i : Fin n => BitVec.ofNat 64 (m (dst + i.val)).toNat

variable {A : Type}

/-- An invalid destination or unrepresentable payload has no update.
    In contrast a stream failure with a valid prefix writes that prefix
    and returns the original terminal along with the exact byte count. -/
def publish (v : View A) (x : A) (m : Bytes) (bits : Nat) (b : Span) (off n : Nat) :
    Option (Bytes × Nat × A) :=
  if Fits bits b off n ∧ (v.words x).length ≤ n ∧ Exact (v.words x) then
    some (update m (b.start + off) (v.words x), (v.words x).length, v.terminal x)
  else none

structure Written (v : View A) (x : A) (m after : Bytes) (bits : Nat)
    (b : Span) (off n : Nat) : Prop where
  size : v.span x ≤ n
  inside : (Span.mk (b.start + off) (v.span x)).inside b
  terminal : v.span (v.terminal x) = 0
  addresses : ∀ i < n, (address bits b.start off i).toNat = b.start + off + i
  bytes : ∀ i (hi : i < (v.words x).length),
    (after (address bits b.start off i).toNat).toNat = (v.words x)[i].toNat
  recover : (readBack after (b.start + off) (v.span x)).foldr v.cons (v.terminal x) = x
  frame : ∀ p, ¬ (Span.mk (b.start + off) (v.span x)).contains p → after p = m p
  disjoint : ∀ (other : Span), (Span.mk (b.start + off) (v.span x)).disjoint other →
    ∀ w, update (replace m other w) (b.start + off) (v.words x) = replace after other w

theorem address_eq {bits off n : Nat} {b : Span} (fit : Fits bits b off n)
    (i : Nat) (hi : i < n) : (address bits b.start off i).toNat = b.start + off + i := by
  simp only [Fits, Span.stop] at fit
  unfold address
  rw [← BitVec.ofNat_add, ← BitVec.ofNat_add]
  exact Nat.mod_eq_of_lt (by omega)

theorem contents {xs : List (BitVec 64)} (exact : Exact xs) (m : Bytes) (dst i : Nat)
    (hi : i < xs.length) : (update m dst xs (dst + i)).toNat = xs[i].toNat := by
  have within : (Span.mk dst xs.length).contains (dst + i) := by
    simp only [Span.contains, Span.stop]
    omega
  have small := exact xs[i] (List.getElem_mem hi)
  simp [update, replace, within, List.getElem?_eq_getElem hi, Nat.mod_eq_of_lt small]

theorem written {v : View A} {x : A} {bits off n : Nat} {b : Span}
    (bound : v.span x ≤ n) (fit : Fits bits b off n) (exact : Exact (v.words x)) (m : Bytes) :
    Written v x m (update m (b.start + off) (v.words x)) bits b off n := by
  refine ⟨bound, ?_, v.ends x, address_eq fit, ?_, ?_, ?_, ?_⟩
  · simp only [Fits, Span.stop] at fit
    simp only [Span.inside, Span.stop]
    omega
  · intro i hi
    rw [address_eq fit i (by rw [v.length] at hi; omega)]
    exact contents exact m _ _ hi
  · rw [← v.length]
    refine Eq.trans (congrArg (fun xs : List (BitVec 64) => xs.foldr v.cons (v.terminal x)) ?_)
      (v.recover x)
    apply List.ext_getElem
    · simp [readBack]
    · intro i _ hi
      simp only [readBack, List.getElem_ofFn]
      rw [contents exact m _ i hi, BitVec.ofNat_toNat, BitVec.setWidth_eq]
  · intro p hp
    rw [← v.length] at hp
    exact outside hp _ _
  · intro other h w
    rw [← v.length] at h
    exact (commute h _ _ _).symm

/-- A total call in the structural semantics and its checked buffer
    observation. The caller supplies the actual initial heap, live owned
    span and width. A backend must establish that its writes and return
    implement publish on that heap. -/
structure Provides {Req : Type → Type} (body : Bodies Req) (r : Req A)
    (v : View A) (spec : A) (n : Nat) : Prop where
  result : Projects body r spec
  bound : v.span spec ≤ n
  observation : ∀ y, Runs body (.call r) y → ∀ m bits b off,
    (publish v y m bits b off n = none ↔ ¬ Fits bits b off n ∨ ¬ Exact (v.words spec)) ∧
    (Fits bits b off n → Exact (v.words spec) →
      ∃ after, publish v y m bits b off n = some (after, v.span spec, v.terminal spec) ∧
        Written v spec m after bits b off n)

theorem provides {Req : Type → Type} {body : Bodies Req} {r : Req A} {v : View A}
    {x spec : A} {n : Nat} (run : Runs body (.call r) x) (agree : x = spec)
    (bound : v.span x ≤ n) : Provides body r v spec n := by
  subst spec
  refine ⟨run.projects, bound, ?_⟩
  intro y call m bits b off
  have same := call.unique run
  subst y
  have room : (v.words x).length ≤ n := (v.length x).symm ▸ bound
  constructor
  · simp only [publish, room, true_and]
    by_cases fit : Fits bits b off n <;> simp [fit]
  · intro fit exact
    refine ⟨_, ?_, written bound fit exact m⟩
    rw [publish, ite_eq_left ⟨fit, room, exact⟩, v.length]

theorem nilExact : Exact [] := by simp [Exact]

theorem consExact {x : BitVec 64} {xs : List (BitVec 64)}
    (head : x.toNat < 256) (tail : Exact xs) : Exact (x :: xs) := by
  intro w hw
  rcases List.mem_cons.mp hw with rfl | h
  · exact head
  · exact tail w h

theorem headExact {x : BitVec 64} {xs : List (BitVec 64)} (h : Exact (x :: xs)) :
    x.toNat < 256 := h x (by simp)

theorem tailExact {x : BitVec 64} {xs : List (BitVec 64)} (h : Exact (x :: xs)) :
    Exact xs := fun w hw => h w (List.mem_cons_of_mem _ hw)

theorem leftExact {x y : BitVec 64} (h : x.toNat < 256) : (x &&& y).toNat < 256 := by
  rw [BitVec.toNat_and]
  exact Nat.lt_of_le_of_lt Nat.and_le_left h

theorem rightExact {x y : BitVec 64} (h : y.toNat < 256) : (x &&& y).toNat < 256 := by
  rw [BitVec.toNat_and]
  exact Nat.lt_of_le_of_lt Nat.and_le_right h

/-- A branch may use exactly the fact established by its test. -/
theorem branchExact (P : A → Prop) (p : Prop) [Decidable p] (x y : A)
    (l : p → P x) (r : ¬p → P y) : P (if p then x else y) := by
  split
  · exact l ‹_›
  · exact r ‹_›

theorem choiceExact (read : A → List (BitVec 64)) (p : Prop) [Decidable p] (x y : A)
    (l : Exact (read x)) (r : Exact (read y)) : Exact (read (if p then x else y)) :=
  branchExact (fun x => Exact (read x)) p x y (fun _ => l) (fun _ => r)

/-- A caller with a fitting byte span needs no range assumption about
the result. The backend still has to implement the specified writes. -/
structure Ready {Req : Type → Type} (body : Bodies Req) (r : Req A)
    (v : View A) (spec : A) (n : Nat) : Prop where
  adapter : Provides body r v spec n
  exact : Exact (v.words spec)

theorem Ready.write {Req : Type → Type} {body : Bodies Req} {r : Req A}
    {v : View A} {spec y : A} {bits off n : Nat} {b : Span}
    (h : Ready body r v spec n) (call : Runs body (.call r) y)
    (m : Bytes) (fit : Fits bits b off n) :
    ∃ after, publish v y m bits b off n = some (after, v.span spec, v.terminal spec) ∧
      Written v spec m after bits b off n :=
  (h.adapter.observation y call m bits b off).2 fit h.exact

end HaleIR.Structural.Output
