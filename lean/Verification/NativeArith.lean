/- Signed remainders by a constant as LLVM compiles them on Linux x86-64
   and macOS ARM64, each proved equal to the source operation on every
   64-bit word. A remainder becomes a multiply by a magic constant: the
   high word of the signed 128-bit product (ARM64 SMULH, the RDX of an
   x86-64 one-operand IMUL), an add, an arithmetic and a logical shift,
   and a multiply back. A test for a zero remainder becomes a multiply by
   the divisor's inverse modulo 2^64, an add and an unsigned compare.
   The two targets emit the same expressions for `stored.hl`'s Adler-32
   (`% 65521`) and its header check (`% 31 != 0`), so one theorem serves
   both. Nothing here reads an instruction: a native reader that writes
   `smulh` for SMULH or IMUL-high states these terms, and the theorems
   rewrite them to `BitVec.srem`. -/
namespace HaleNative.Arith
/-- The high word of the signed 128-bit product: ARM64 SMULH, and the
    RDX of x86-64's one-operand IMUL. -/
def smulh (a b : BitVec 64) : BitVec 64 := BitVec.ofInt 64 ((a.toInt * b.toInt) / 2^64)

private theorem bmod64 {v : Int} (lo : -2^63 ≤ v) (hi : v < 2^63) :
    v.bmod (2^64) = v := by
  rw [Int.bmod_def]; split <;> omega

private theorem toInt_bounds (x : BitVec 64) : -2^63 ≤ x.toInt ∧ x.toInt < 2^63 := by
  rw [BitVec.toInt_eq_toNat_cond]; have := x.isLt; split <;> omega

/-- The sign word of `t`: bit 63 shifted down. -/
private theorem toInt_sign (t : BitVec 64) :
    (t >>> 63).toInt = if t.toInt < 0 then 1 else 0 := by
  rw [BitVec.toInt_eq_toNat_cond (t >>> 63), BitVec.toNat_ushiftRight,
    BitVec.toInt_eq_toNat_cond t]
  have := t.isLt
  simp only [Nat.shiftRight_eq_div_pow]
  split <;> split <;> split <;> omega

/-- The sequence both targets emit for `x % 65521` on a signed word. -/
theorem srem_65521 (x : BitVec 64) :
    let t := smulh x 0x800780708697e2e7#64 + x
    x - (t.sshiftRight 15 + t >>> 63) * 65521#64 = x.srem 65521#64 := by
  intro t
  apply BitVec.eq_of_toInt_eq
  obtain ⟨lo, hi⟩ := toInt_bounds x
  have hm : (0x800780708697e2e7#64).toInt = -9221260491235007769 := by decide
  have hd : (65521#64).toInt = 65521 := by decide
  -- The product's high word is a small multiple of x, and t is about x / 2.
  have hv : (smulh x 0x800780708697e2e7#64).toInt
      = (x.toInt * (-9221260491235007769)) / 2^64 := by
    unfold smulh; rw [BitVec.toInt_ofInt, hm]; apply bmod64 <;> omega
  have ht : t.toInt = (x.toInt * (-9221260491235007769)) / 2^64 + x.toInt := by
    show (smulh x 0x800780708697e2e7#64 + x).toInt = _
    rw [BitVec.toInt_add, hv]; apply bmod64 <;> omega
  have hs : (t.sshiftRight 15).toInt = t.toInt / 2^15 := by
    rw [BitVec.toInt_sshiftRight, Int.shiftRight_eq_div_pow]; rfl
  have hq : (t.sshiftRight 15 + t >>> 63).toInt
      = t.toInt / 2^15 + (if t.toInt < 0 then 1 else 0) := by
    rw [BitVec.toInt_add, hs, toInt_sign]; apply bmod64 <;> split <;> omega
  have hp : ((t.sshiftRight 15 + t >>> 63) * 65521#64).toInt
      = (t.toInt / 2^15 + (if t.toInt < 0 then 1 else 0)) * 65521 := by
    rw [BitVec.toInt_mul, hq, hd]; apply bmod64 <;> split <;> omega
  rw [BitVec.toInt_sub, hp, BitVec.toInt_srem, hd, ht]
  rw [bmod64 (by split <;> omega) (by split <;> omega)]
  rw [Int.tmod_eq_emod]
  split <;> split <;> omega

-- The signed value of a word, from its unsigned value.
private theorem signed (x : BitVec 64) :
    x.toInt = if (x.toNat : Int) < 2^63 then (x.toNat : Int) else (x.toNat : Int) - 2^64 := by
  rw [BitVec.toInt_eq_toNat_cond]; have := x.isLt; split <;> split <;> omega

-- `x.srem 31 = 0` exactly when the signed value is a multiple of 31.
private theorem srem31_zero (x : BitVec 64) :
    x.srem 31#64 = 0 ↔ ∃ m : Int, x.toInt = 31 * m := by
  have hd : (31#64).toInt = 31 := by decide
  constructor
  · intro h
    have h2 := congrArg BitVec.toInt h
    rw [BitVec.toInt_srem, hd, show (0 : BitVec 64).toInt = 0 by decide, Int.tmod_def] at h2
    exact ⟨x.toInt.tdiv 31, by omega⟩
  · rintro ⟨m, hm⟩
    apply BitVec.eq_of_toInt_eq
    rw [BitVec.toInt_srem, hd, show (0 : BitVec 64).toInt = 0 by decide, hm]
    exact Int.mul_tmod_right 31 m

-- Below the bound: x ≡ 31 · (r - A) modulo 2^64, and the signed value
-- is that multiple of 31. (31 · M′ = 1 + 29 · 2^64.)
private theorem forward (n s y q r : Nat) (nlt : n < 2^64)
    (hy : n * 17256631552825064415 = 2^64 * s + y)
    (hq : y + 297528130221121800 = 2^64 * q + r) (h : r < 595056260442243601) :
    ∃ m : Int, (if (n : Int) < 2^63 then (n : Int) else (n : Int) - 2^64) = 31 * m := by
  obtain ⟨k, hk⟩ : ∃ k : Int,
      (n : Int) = 31 * ((r : Int) - 297528130221121800) + 2^64 * k :=
    ⟨31 * (q : Int) - 29 * (n : Int) + 31 * (s : Int), by omega⟩
  have k01 : k = 0 ∨ k = 1 := by omega
  refine ⟨(r : Int) - 297528130221121800, ?_⟩
  rcases k01 with rfl | rfl <;> split <;> omega

-- A multiple of 31: y ≡ m modulo 2^64, so y + A lands below 2A + 1.
private theorem backward (n s y : Nat) (m : Int) (nlt : n < 2^64) (ylt : y < 2^64)
    (hy : n * 17256631552825064415 = 2^64 * s + y)
    (hm : (if (n : Int) < 2^63 then (n : Int) else (n : Int) - 2^64) = 31 * m) :
    (y + 297528130221121800) % 2^64 < 595056260442243601 := by
  obtain ⟨j, hj, j01, mlo, mhi⟩ : ∃ j : Int, (n : Int) = 31 * m + 2^64 * j ∧ (j = 0 ∨ j = 1) ∧
      -297528130221121800 ≤ m ∧ m ≤ 297528130221121800 := by
    split at hm
    · exact ⟨0, by omega, Or.inl rfl, by omega, by omega⟩
    · exact ⟨1, by omega, Or.inr rfl, by omega, by omega⟩
  obtain ⟨k, hk⟩ : ∃ k : Int, (y : Int) = m + 2^64 * k :=
    ⟨29 * m + j * 17256631552825064415 - (s : Int), by
      rcases j01 with rfl | rfl <;> omega⟩
  have k01 : k = 0 ∨ k = 1 := by omega
  rcases k01 with rfl | rfl <;> omega

/-- The divisibility test LLVM emits for `x % 31 != 0` on a signed word:
    multiply by the inverse of 31 modulo 2^64, add A = ⌊(2^63 - 1) / 31⌋,
    and compare, unsigned, below 2A + 1. -/
theorem div31 (x : BitVec 64) :
    x * 0xef7bdef7bdef7bdf#64 + 0x0421084210842108#64 < 0x0842108421084211#64 ↔
      x.srem 31#64 = 0 := by
  rw [srem31_zero, signed, BitVec.lt_def, BitVec.toNat_add, BitVec.toNat_mul]
  simp only [BitVec.toNat_ofNat]
  rw [show (17256631552825064415 : Nat) % 2^64 = 17256631552825064415 from rfl,
    show (297528130221121800 : Nat) % 2^64 = 297528130221121800 from rfl,
    show (595056260442243601 : Nat) % 2^64 = 595056260442243601 from rfl]
  have nlt := x.isLt
  generalize x.toNat = n at nlt ⊢
  obtain ⟨s, y, ylt, hy, hyeq⟩ : ∃ s y : Nat, y < 2^64 ∧
      n * 17256631552825064415 = 2^64 * s + y ∧ n * 17256631552825064415 % 2^64 = y :=
    ⟨_, _, Nat.mod_lt _ (by decide), (Nat.div_add_mod _ _).symm, rfl⟩
  rw [hyeq]
  constructor
  · intro h
    exact forward n s y _ _ nlt hy (Nat.div_add_mod _ _).symm h
  · rintro ⟨m, hm⟩
    exact backward n s y m nlt ylt hy hm

end HaleNative.Arith
