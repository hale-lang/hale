/- A signed upper check becomes an unsigned byte guarantee only with
   an independent lower bound. Indexed traversals discharge that lower
   bound using the remaining length and their actual starting position. -/
namespace HaleIR.Structural.Output.Index

theorem low {x stop : BitVec 64} (hx : x.toNat < 2^63) (lt : x.toInt < stop.toInt)
    (upper : stop.toNat ≤ 256) : x.toNat < 256 := by
  rw [BitVec.toInt_eq_toNat_of_lt (x := x) (by omega),
      BitVec.toInt_eq_toNat_of_lt (x := stop) (by omega)] at lt
  omega

theorem current {x : BitVec 64} {n : Nat} (fits : x.toNat + (n + 1) ≤ 2^63) :
    x.toNat < 2^63 := by omega

theorem advance {x : BitVec 64} {n : Nat} (fits : x.toNat + (n + 1) ≤ 2^63) :
    (x + 1#64).toNat + n ≤ 2^63 := by
  rw [BitVec.toNat_add, BitVec.toNat_one (by decide), Nat.mod_eq_of_lt (by omega)]
  omega

theorem start {n : Nat} (h : n ≤ 2^63) : (0#64).toNat + n ≤ 2^63 := by
  simpa using h

theorem bounded {n : Nat} {count : BitVec 64} (len : n ≤ count.toNat)
    (small : count.toNat < 2^63) : n ≤ 2^63 :=
  Nat.le_trans len (Nat.le_of_lt small)

theorem natural {x : BitVec 64} {a b : Nat} (hx : Band x a b) (limit : b < 2^63) :
    x.toNat < 2^63 := Nat.lt_of_le_of_lt hx.upper limit

theorem mask (x y : BitVec 64) : Band (x &&& y) 0 y.toNat := by
  constructor
  · exact Nat.zero_le _
  · rw [BitVec.toNat_and]
    exact Nat.and_le_right

end HaleIR.Structural.Output.Index
