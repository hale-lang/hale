/- Nonnegative signed-word polynomials. A tracked intermediate carries
both an upper bound and a residue modulo a common positive divisor.
Bounds apply before each machine instruction, including before srem. -/
namespace Residue

structure Tracks (m hi : Nat) (x : BitVec 64) (p : Nat) : Prop where
  bound : x.toNat ≤ hi
  residue : x.toNat % m = p % m

variable {m k l p q : Nat} {x y : BitVec 64}

theorem input (h : x.toNat < m) : Tracks m (m - 1) x x.toNat :=
  ⟨Nat.le_pred_of_lt h, rfl⟩

theorem literal (m n : Nat) (fits : n < 2^63) : Tracks m n (BitVec.ofNat 64 n) n := by
  constructor <;> simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt (show n < 2^64 by omega), Nat.le_refl]

/-- Reduce the coefficient only in the polynomial. The bound still
uses the original literal, including at every enclosing operation. -/
theorem coefficient (m n r : Nat) (fits : n < 2^63) (reduced : n % m = r) :
    Tracks m n (BitVec.ofNat 64 n) r := by
  have t := literal m n fits
  exact ⟨t.bound, t.residue.trans (by rw [← reduced, Nat.mod_mod])⟩

theorem mask (m k : Nat) (x : BitVec 64) :
    Tracks m k (x &&& BitVec.ofNat 64 k) (x &&& BitVec.ofNat 64 k).toNat := by
  refine ⟨?_, rfl⟩
  rw [BitVec.toNat_and, BitVec.toNat_ofNat]
  exact Nat.le_trans Nat.and_le_right (Nat.mod_le _ _)

theorem add (a : Tracks m k x p) (b : Tracks m l y q) (fits : k + l < 2^63) :
    Tracks m (k+l) (x+y) (p+q) := by
  have room := Nat.add_le_add a.bound b.bound
  have exactWord : (x+y).toNat = x.toNat + y.toNat := by
    rw [BitVec.toNat_add, Nat.mod_eq_of_lt (by omega)]
  refine ⟨exactWord ▸ room, ?_⟩
  rw [exactWord, Nat.add_mod, a.residue, b.residue, ← Nat.add_mod]

theorem mul (a : Tracks m k x p) (b : Tracks m l y q) (fits : k * l < 2^63) :
    Tracks m (k*l) (x*y) (p*q) := by
  have room := Nat.mul_le_mul a.bound b.bound
  have exactWord : (x*y).toNat = x.toNat * y.toNat := by
    rw [BitVec.toNat_mul, Nat.mod_eq_of_lt (by omega)]
  refine ⟨exactWord ▸ room, ?_⟩
  rw [exactWord, Nat.mul_mod, a.residue, b.residue, ← Nat.mul_mod]

theorem rem (a : Tracks m k x p) (fits : k < 2^63) (pos : 0 < m) (small : m < 2^63) :
    Tracks m (m - 1) (x.srem (BitVec.ofNat 64 m)) p := by
  have divisor : (BitVec.ofNat 64 m).toNat = m := by
    rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]
  have hx : x.msb = false := by
    have := a.bound
    rw [BitVec.msb_eq_decide, decide_eq_false_iff_not]
    omega
  have hm : (BitVec.ofNat 64 m).msb = false := by
    rw [BitVec.msb_eq_decide, divisor, decide_eq_false_iff_not]
    omega
  have value : (x.srem (BitVec.ofNat 64 m)).toNat = x.toNat % m := by
    rw [BitVec.srem_eq, hx, hm]
    exact BitVec.toNat_umod.trans (by rw [divisor])
  constructor
  · rw [value]
    exact Nat.le_pred_of_lt (Nat.mod_lt _ pos)
  · rw [value, Nat.mod_mod]
    exact a.residue

theorem reduced (a : Tracks m k x p) (lt : k < m) : x.toNat < m :=
  Nat.lt_of_le_of_lt a.bound lt

theorem same (a : Tracks m k x p) (b : Tracks m l y q)
    (u : k < m) (v : l < m) (eq : p = q) : x = y := by
  have h := a.residue.trans ((congrArg (· % m) eq).trans b.residue.symm)
  rw [Nat.mod_eq_of_lt (reduced a u), Nat.mod_eq_of_lt (reduced b v)] at h
  exact BitVec.eq_of_toNat_eq h

end Residue
