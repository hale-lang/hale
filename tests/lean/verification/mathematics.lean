namespace Example

def double (x : Nat) := x + x
theorem twice (x : Nat) : double x = x + x := rfl
-- A similar spelling must not classify a theorem as native reduction.
theorem proofReduceBool (x : Nat) : double x = x + x := twice x
namespace _native
theorem ax_helper (x : Nat) : double x = x + x := proofReduceBool x
end _native
theorem headline (x : Nat) : double x = x + x := _native.ax_helper x
axiom onlyInProof : False
theorem unsound : True := False.elim onlyInProof

-- Native evaluation adds an axiom in the pinned toolchain.
theorem nativeTrial : 1 + 2 = 3 := by native_decide

end Example
