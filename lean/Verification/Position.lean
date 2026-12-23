/- A mathematical buffer index witnesses the signed interpretation of
the corresponding word at each step of address calculation. -/
namespace HaleIR.Position

abbrev W := BitVec 64
def Fits (x : W) (n : Nat) : Prop := x.toInt = (n : Int)
variable {x y : W} {i j : Nat}

theorem input (x : W) (h : 0 ≤ x.toInt) : Fits x x.toInt.toNat := by
  unfold Fits
  omega

theorem literal (x : W) (i : Nat) (h : x.toInt = (i : Int)) : Fits x i := h

private theorem fit {n : Nat} (h : n < 2^63) : (n : Int).bmod (2^64) = n :=
  Int.bmod_eq_of_le (by omega) (by omega)

theorem add (hx : Fits x i) (hy : Fits y j) (safe : i+j < 2^63) :
    Fits (x+y) (i+j) := by
  unfold Fits at *
  rw [BitVec.toInt_add, hx, hy, ← Int.natCast_add, fit safe]

theorem mul (hx : Fits x i) (hy : Fits y j) (safe : i*j < 2^63) :
    Fits (x*y) (i*j) := by
  unfold Fits at *
  rw [BitVec.toInt_mul, hx, hy, ← Int.natCast_mul, fit safe]

theorem mulRight (hx : Fits x i) (hy : Fits y j) (safe : j*i < 2^63) :
    Fits (x*y) (j*i) := by
  rw [Nat.mul_comm] at safe ⊢
  exact mul hx hy safe

theorem le (hx : Fits x i) (hy : Fits y j) (h : i ≤ j) : x.toInt ≤ y.toInt := by
  unfold Fits at *
  omega

theorem lt (hx : Fits x i) (hy : Fits y j) (h : i < j) : x.toInt < y.toInt := by
  unfold Fits at *
  omega

end HaleIR.Position
