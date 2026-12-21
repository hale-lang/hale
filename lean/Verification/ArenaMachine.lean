/- Relate the word-level reservation to the allocator model. -/
namespace HaleMachine
open HaleArena

private theorem word (x : Nat) (h : x < 2^64) : (BitVec.ofNat 64 x).toNat = x := by
  simp [BitVec.toNat_ofNat, Nat.mod_eq_of_lt h]

theorem bumpW_bump {c : Chunk} {n a : Nat} (ok : Valid ⟨64,40,8,16⟩ c n a) :
    (bumpW ⟨40,8,16⟩ (BitVec.ofNat 64 c.address) (BitVec.ofNat 64 c.used)
      (BitVec.ofNat 64 c.capacity) (BitVec.ofNat 64 n) (BitVec.ofNat 64 a)).map
      (fun r => (r.1.toNat,r.2.toNat)) = bump ⟨64,40,8,16⟩ c n a := by
  obtain ⟨k,hk⟩ := ok.power
  have fits := ok.fits
  have mapped := ok.mapped
  have within := ok.within
  simp only [Layout.base] at fits mapped
  have apos : 0 < alignment a := hk ▸ Nat.two_pow_pos k
  have npos : 0 < nonzero n := by unfold nonzero; omega
  have hA : alignW (BitVec.ofNat 64 a) = BitVec.ofNat 64 (alignment a) := by
    unfold alignW alignment
    by_cases h : a = 0
    · simp [h]
    · have lt : a < 2^64 := by unfold alignment at fits; simp [h] at fits; omega
      have ne : BitVec.ofNat 64 a ≠ 0 := by
        intro e
        have t := congrArg BitVec.toNat e
        rw [word a lt] at t
        exact h (by simpa using t)
      simp [h]
      intro e
      exact absurd e ne
  have hN : sizeW (BitVec.ofNat 64 n) = BitVec.ofNat 64 (nonzero n) := by
    unfold sizeW nonzero
    by_cases h : n = 0
    · simp [h]
    · have lt : n < 2^64 := by unfold nonzero at fits; omega
      have ne : BitVec.ofNat 64 n ≠ 0 := by
        intro e
        have t := congrArg BitVec.toNat e
        rw [word n lt] at t
        exact h (by simpa using t)
      have : max n 1 = n := by omega
      simp [this]
      intro e
      exact absurd e ne
  have rawLt : c.address + 40 + c.used + alignment a - 1 < 2^64 := by omega
  have mfact := clearLow (c.address + 40 + c.used + alignment a - 1) 64 k rawLt (by rw [← hk]; omega)
  rw [← hk] at mfact
  have q := Nat.mod_add_div (c.address + 40 + c.used + alignment a - 1) (alignment a)
  rw [Nat.mul_comm] at q
  have rem := Nat.mod_lt (c.address + 40 + c.used + alignment a - 1) apos
  have hi : (c.address + 40 + c.used + alignment a - 1) &&& (2^64 - alignment a) ≤
      c.address + 40 + c.used + alignment a - 1 := Nat.and_le_left
  have e1 : BitVec.ofNat 64 c.address + (40 : W) + BitVec.ofNat 64 c.used +
      BitVec.ofNat 64 (alignment a) - (1 : W) =
      BitVec.ofNat 64 (c.address + 40 + c.used + alignment a - 1) := by bv_omega
  have e2 : BitVec.ofNat 64 (c.address + 40 + c.used + alignment a - 1) &&&
      (- BitVec.ofNat 64 (alignment a)) =
      BitVec.ofNat 64 ((c.address + 40 + c.used + alignment a - 1) &&& (2^64 - alignment a)) := by
    apply BitVec.eq_of_toNat_eq
    have al : alignment a < 2^64 := by omega
    simp only [BitVec.toNat_and, BitVec.toNat_neg, BitVec.toNat_ofNat]
    rw [Nat.mod_eq_of_lt rawLt, Nat.mod_eq_of_lt al, Nat.mod_eq_of_lt (by omega : 2^64 - alignment a < 2^64)]
    exact (Nat.mod_eq_of_lt (by omega)).symm
  have lo : c.address + 40 + c.used ≤
      (c.address + 40 + c.used + alignment a - 1) &&& (2^64 - alignment a) := by omega
  unfold bumpW bump
  simp only [hA,hN,Layout.base,e1,e2,Nat.mod_eq_of_lt rawLt]
  clear hA hN e1 e2 mfact q rem
  generalize (c.address + 40 + c.used + alignment a - 1) &&& (2^64 - alignment a) = m at *
  have e3 : BitVec.ofNat 64 m - (BitVec.ofNat 64 c.address + (40 : W)) + BitVec.ofNat 64 (nonzero n) =
      BitVec.ofNat 64 ((m - (c.address + 40) + nonzero n) % 2^64) := by bv_omega
  have e4 : BitVec.ofNat 64 c.address + (40 : W) + (BitVec.ofNat 64 m - (BitVec.ofNat 64 c.address + (40 : W))) =
      BitVec.ofNat 64 ((c.address + 40 + (m - (c.address + 40))) % 2^64) := by bv_omega
  have cap : c.capacity < 2^64 := by omega
  simp only [e3,e4,BitVec.le_def,BitVec.toNat_ofNat,Nat.mod_mod,Nat.mod_eq_of_lt cap]
  split <;> simp

/-- The reservation path on a valid head chunk, read out of the entry
    state: `bump`'s pointer after one store of its cursor, or an exit
    to the growth path with memory untouched. -/
def reserves (abi : Convention) (code : List Nat) : Prop :=
  ∀ (c : Chunk) (n a : Nat), Valid ⟨64,40,8,16⟩ c n a → ∀ (mem : W → W) (ρ : Nat → W),
    ρ abi.arena ≠ 0 → mem (ρ abi.arena) = BitVec.ofNat 64 c.address →
    mem (BitVec.ofNat 64 c.address + 8) = BitVec.ofNat 64 c.used →
    mem (BitVec.ofNat 64 c.address + 16) = BitVec.ofNat 64 c.capacity →
    ρ abi.size = BitVec.ofNat 64 n → ρ 2 = BitVec.ofNat 64 a →
    (abi.decode code).run mem ρ = some (match bump ⟨64,40,8,16⟩ c n a with
      | some (p,u) => .ret (BitVec.ofNat 64 p)
          [(BitVec.ofNat 64 c.address + 8,BitVec.ofNat 64 u)]
      | none => .leave ((abi.decode code).exit.getD 0) [])

theorem reserves_checked {abi : Convention} {code : List Nat} (h : checked abi code ⟨40,8,16⟩) : reserves abi code := by
  intro c n a ok mem ρ arena head used cap size align
  have b := bumpW_bump ok
  rw [h mem ρ]
  have live := ok.live
  have mapped := ok.mapped
  simp only [Layout.base] at mapped
  have nz : BitVec.ofNat 64 c.address ≠ (0 : W) := by
    intro e
    have t := congrArg BitVec.toNat e
    rw [word _ (by omega)] at t
    simp at t
    omega
  simp only [fast, ite_eq_right arena, head, ite_eq_right nz, used, cap, size, align]
  generalize bumpW ⟨40,8,16⟩ (BitVec.ofNat 64 c.address) (BitVec.ofNat 64 c.used)
    (BitVec.ofNat 64 c.capacity) (BitVec.ofNat 64 n) (BitVec.ofNat 64 a) = r at b ⊢
  cases r with
  | none =>
    simp only [Option.map] at b
    rw [← b]
  | some pair =>
    obtain ⟨p,u⟩ := pair
    simp only [Option.map] at b
    rw [← b]
    simp

end HaleMachine
