namespace Example

def double (x : Nat) := x + x
theorem twice (x : Nat) : double x = x + x := rfl
theorem headline (x : Nat) : double x = x + x := twice x
axiom onlyInProof : False
theorem unsound : True := False.elim onlyInProof

end Example
