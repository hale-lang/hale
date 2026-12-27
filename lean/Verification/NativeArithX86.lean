/- Universal 64-bit arithmetic identities for x86-64 code sequences
   emitted in recursive stream workers. Each theorem is proved over all
   `BitVec 64` words from `HaleNative.Arith` and standard `BitVec`
   arithmetic alone. -/
namespace HaleNative.Arith.X86

/-- A byte combined by bitwise OR with a word shifted left by one byte
    is their 64-bit sum, regardless of operand order. -/
theorem orByteShl (c x : BitVec 64) :
    (c <<< 8 ||| (x &&& 255#64)) = (x &&& 255#64) + c * 256#64 := by
  apply BitVec.eq_of_toNat_eq
  simp only [BitVec.toNat_or, BitVec.toNat_and, BitVec.toNat_shiftLeft,
    BitVec.toNat_add, BitVec.toNat_mul, BitVec.toNat_ofNat]
  rw [show (255 : Nat) % 2^64 = 2^8 - 1 from rfl,
    show (256 : Nat) % 2^64 = 256 from rfl,
    Nat.and_two_pow_sub_one_eq_mod,
    show c.toNat <<< 8 % 2^64 = (c.toNat % 2^56) <<< 8 by
      rw [Nat.shiftLeft_eq]; omega,
    ← Nat.shiftLeft_add_eq_or_of_lt (by omega : x.toNat % 2^8 < 2^8),
    Nat.shiftLeft_eq]
  omega

/-- Inside `srem 31`, the x86-64 shifted-OR header assembly `(c <<< 8) |||
    (x &&& 255)` equals the source's `(x &&& 255) + c * 256`, while
    leaving standalone bitwise insertions in other phases untouched. -/
theorem header31Shl (c x : BitVec 64) :
    (c <<< 8 ||| (x &&& 255#64)).srem 31#64 = ((x &&& 255#64) + c * 256#64).srem 31#64 := by
  rw [orByteShl]

/-- The `% 31 = 0` inverse-multiply divisibility test in the biased
    unsigned-compare normal form when the magic multiplier sits on the
    right of `*`. -/
theorem div31Right (w : BitVec 64) :
    ((BitVec.toNat (297528130221121800#64 + w * 17256631552825064415#64) : Int) -
        9223372036854775808 < -8628315776412532207) ↔
      w.srem 31#64 = 0#64 := by
  rw [BitVec.add_comm 297528130221121800#64]
  have h := HaleNative.Arith.div31 w
  rw [BitVec.lt_def] at h
  rw [show (0#64 : BitVec 64) = 0 from rfl, ← h,
    show (0x0842108421084211#64).toNat = 595056260442243601 from rfl,
    show (0xef7bdef7bdef7bdf#64 : BitVec 64) = 17256631552825064415#64 from rfl,
    show (0x0421084210842108#64 : BitVec 64) = 297528130221121800#64 from rfl]
  omega

/-- The `% 31 = 0` inverse-multiply divisibility test as x86-64 `imulq`
    into the register holding `0xef7bdef7bdef7bdf` states it, with the
    constant multiplier on the left of `*`. -/
theorem div31Left (w : BitVec 64) :
    ((BitVec.toNat (297528130221121800#64 + 17256631552825064415#64 * w) : Int) -
        9223372036854775808 < -8628315776412532207) ↔
      w.srem 31#64 = 0#64 := by
  rw [BitVec.mul_comm 17256631552825064415#64 w]
  exact div31Right w

end HaleNative.Arith.X86
