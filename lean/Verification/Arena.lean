/- Arena bump allocation on an existing live chunk. Both backends align
   the absolute address and subtract the data base. Aligning only the
   offset would fail on a chunk with a misaligned header. -/
namespace HaleArena
open HaleMemory

private theorem clearLow (x bits k : Nat) (hx : x < 2^bits) (hk : 2^k ≤ 2^bits) :
    x &&& (2^bits - 2^k) = (x / 2^k) * 2^k := by
  have pos : 0 < 2^k := Nat.two_pow_pos k
  have hm : 2^k - 1 < 2^bits := by omega
  apply Nat.eq_of_testBit_eq
  intro i
  have mask := Nat.testBit_two_pow_sub_succ hm i
  rw [Nat.sub_add_cancel pos, Nat.testBit_two_pow_sub_one] at mask
  rw [Nat.testBit_and, mask, Nat.testBit_mul_two_pow, Nat.testBit_div_two_pow]
  by_cases lo : i < k
  · simp [lo, Nat.not_le.mpr lo]
  · rw [Nat.sub_add_cancel (Nat.le_of_not_lt lo)]
    by_cases hi : i < bits
    · simp [hi,lo,Nat.le_of_not_lt lo]
    · have lt : x < 2^i := Nat.lt_of_lt_of_le hx
        (Nat.pow_le_pow_right (by decide) (Nat.le_of_not_lt hi))
      simp [Nat.testBit_lt_two_pow lt]

structure Chunk where
  address : Nat
  used : Nat
  capacity : Nat

structure Layout where
  bits : Nat
  header : Nat
  usedOffset : Nat
  capOffset : Nat
  deriving DecidableEq

def Layout.base (l : Layout) (c : Chunk) := c.address + l.header

def nonzero (n : Nat) := max n 1
def alignment (a : Nat) := if a = 0 then 8 else a

/-- Excludes wrapping requests, unrepresentable Wasm32 sizes and invalid
    alignments. The data region does not have to start aligned. -/
structure Valid (l : Layout) (c : Chunk) (n a : Nat) : Prop where
  live : 0 < c.address
  within : c.used ≤ c.capacity
  mapped : l.base c + c.capacity ≤ 2^l.bits
  power : ∃ k, alignment a = 2^k
  fits : l.base c + c.used + alignment a - 1 + nonzero n < 2^l.bits

/-- The capacity miss transfers to the slow path, without committing
    a new used count. The returned pair on success is pointer and cursor. -/
def bump (l : Layout) (c : Chunk) (n a : Nat) : Option (Nat × Nat) :=
  let base := l.base c
  let raw := base + c.used + alignment a - 1
  let off := ((raw % 2^l.bits) &&& (2^l.bits - alignment a)) - base
  let endOff := (off + nonzero n) % 2^l.bits
  if endOff ≤ c.capacity then some ((base + off) % 2^l.bits, endOff) else none

def reserve (l : Layout) (c : Chunk) (n a : Nat) : Span :=
  let raw := l.base c + c.used + alignment a - 1
  ⟨raw / alignment a * alignment a, nonzero n⟩

theorem geometry {l : Layout} {c : Chunk} {n a : Nat} (ok : Valid l c n a) :
    let s := reserve l c n a
    l.base c + c.used ≤ s.start ∧ s.start < l.base c + c.used + alignment a ∧
    s.start % alignment a = 0 ∧ s.stop < 2^l.bits := by
  obtain ⟨k,h⟩ := ok.power
  have pos : 0 < alignment a := h ▸ Nat.two_pow_pos k
  have fits := ok.fits
  let raw := l.base c + c.used + alignment a - 1
  have q := Nat.mod_add_div raw (alignment a)
  rw [Nat.mul_comm] at q
  have rem := Nat.mod_lt raw pos
  simp only [reserve, Span.stop]
  unfold raw at *
  exact ⟨by omega, by omega, Nat.mul_mod_left _ _, by omega⟩

theorem simulates {l : Layout} {c : Chunk} {n a : Nat} (ok : Valid l c n a) :
    let s := reserve l c n a
    bump l c n a = if s.stop ≤ l.base c + c.capacity
      then some (s.start, s.stop - l.base c) else none := by
  obtain ⟨k,h⟩ := ok.power
  have fits := ok.fits
  have live := ok.live
  have facts := geometry ok
  have sz : 0 < nonzero n := by unfold nonzero; omega
  have mask : alignment a ≤ 2^l.bits := by omega
  have eq := clearLow (l.base c + c.used + alignment a - 1) l.bits k
    (by omega) (by omega)
  rw [← h] at eq
  simp only [reserve, Span.stop] at facts
  unfold bump
  simp only [Nat.mod_eq_of_lt (show l.base c + c.used + alignment a - 1 < 2^l.bits by omega), eq]
  rw [Nat.mod_eq_of_lt (by omega)]
  split <;> split <;> simp only [Span.stop, reserve] at *
  · rw [Nat.mod_eq_of_lt (by omega)]
    congr 2 <;> omega
  · omega
  · omega

def outcome (l : Layout) (c : Chunk) (n a : Nat) : Prop :=
  let s := reserve l c n a
  (bump l c n a = none ↔ l.base c + c.capacity < s.stop) ∧
  ∀ p u, bump l c n a = some (p,u) →
    l.base c + c.used ≤ p ∧ p % alignment a = 0 ∧
    p + nonzero n = l.base c + u ∧ c.used < u ∧ u ≤ c.capacity ∧
    ∀ prior : Span, prior.stop ≤ l.base c + c.used →
      prior.disjoint ⟨p, nonzero n⟩ ∧
      ∀ m v w : Bytes, replace (replace m prior v) ⟨p, nonzero n⟩ w =
        replace (replace m ⟨p, nonzero n⟩ w) prior v

theorem safe {l : Layout} {c : Chunk} {n a : Nat} (ok : Valid l c n a) :
    outcome l c n a := by
  have geo := geometry ok
  have eq := simulates ok
  dsimp only [outcome]
  rw [eq]
  split
  · rename_i fits
    refine ⟨by simp [Nat.not_lt.mpr fits],?_⟩
    intro p u h
    obtain ⟨rfl,rfl⟩ := Option.some.inj h |> Prod.mk.inj
    have pos : 0 < nonzero n := by unfold nonzero; omega
    have size : (reserve l c n a).size = nonzero n := rfl
    simp only [Span.stop] at geo fits
    refine ⟨geo.1,geo.2.2.1,?_,?_,?_,?_⟩
    · simp only [Span.stop]; omega
    · simp only [Span.stop]; omega
    · simp only [Span.stop]; omega
    · intro prior h
      have d : prior.disjoint ⟨(reserve l c n a).start, nonzero n⟩ :=
        Or.inl (Nat.le_trans h geo.1)
      exact ⟨d,commute d⟩
  · rename_i miss
    simp [Nat.lt_of_not_ge miss]

/-- A trace contains commits in cursor-store order. Each step may
    belong to a different worker holding exclusive access. -/
inductive Trace (l : Layout) : Chunk → List Span → Chunk → Prop where
  | nil (c) : Trace l c [] c
  | cons {c tail stop n a p u} : Valid l c n a → bump l c n a = some (p,u) →
      Trace l {c with used := u} tail stop → Trace l c (⟨p, nonzero n⟩ :: tail) stop

theorem separated {l : Layout} {c last : Chunk} {xs : List Span} (t : Trace l c xs last) :
    xs.Pairwise Span.disjoint ∧ ∀ b ∈ xs, l.base c + c.used ≤ b.start ∧ b.stop ≤ l.base c + c.capacity := by
  induction t with
  | nil => simp
  | @cons c tail _ n a p u valid step _ ih =>
    have ⟨next,_,stop,_,cap,_⟩ := (safe valid).2 p u step
    have rest : ∀ b ∈ tail, l.base c + u ≤ b.start ∧ b.stop ≤ l.base c + c.capacity := ih.2
    refine ⟨List.pairwise_cons.mpr ⟨?_,ih.1⟩,?_⟩
    · intro b hb
      exact Or.inl (Nat.le_trans (Nat.le_of_eq stop) (rest b hb).1)
    · intro b hb
      rcases List.mem_cons.mp hb with rfl|h
      · exact ⟨next,Nat.le_trans (Nat.le_of_eq stop) (Nat.add_le_add_left cap _)⟩
      · obtain ⟨lo,hi⟩ := rest b h
        exact ⟨by omega,hi⟩

def certified (code : Option Layout) (l : Layout) : Prop :=
  code = some l ∧ (∀ c n a, Valid l c n a → outcome l c n a) ∧
    ∀ c last xs, Trace l c xs last → xs.Pairwise Span.disjoint

theorem checked {code : Option Layout} {l : Layout} (dec : code = some l) :
    certified code l :=
  ⟨dec,fun _ _ _ h => safe h,fun _ _ _ h => (separated h).1⟩
end HaleArena
