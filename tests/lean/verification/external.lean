import Proofs

/- Adversarial checks over the generic interface. -/
open HaleCore HaleCore.Ownership HaleIR.Buffer

example : ¬ Error 0 (.returned 1) 0 0 := by
  intro bad
  have tooLarge := bad 1 rfl
  exact (by decide : ¬ ((0 : Int) ≤ (0 : W).toInt - (1 : W).toInt)) tooLarge.1

example (x why : W) (a b : Int) : Error x (.failed why) a b := by
  intro y h
  contradiction

variable {s : Shape} {v : View} {P : Prog} {c : Config} {heap : Bytes}
    {loans : Loans} {i : Instance} {d : Output} {before after : Memory}

example (past : d.length ≤ d.index) : ¬ Store s v P c heap loans i d before after :=
  fun out => (Nat.not_lt.mpr past) out.inBounds

example (borrowed : loans d.allocation i) : ¬ Store s v P c heap loans i d before after :=
  fun out => out.privateOutput _ borrowed

example {p n : Nat} (arg : s.widths[p]? = some (some n))
    (alias : v.allocation p = d.allocation) : ¬ Store s v P c heap loans i d before after :=
  fun out => out.separate p n arg alias

example {p n j : Nat} {k : Address} (l : Layout s v P c heap loans i)
    (arg : s.widths[p]? = some (some n)) (within : j < n) (byte : k < 8)
    (changed : after (v.addr p j + k) ≠ before (v.addr p j + k)) :
    ¬ Frame s v heap before after :=
  fun f => changed (l.keeps f p n arg j within k byte)
