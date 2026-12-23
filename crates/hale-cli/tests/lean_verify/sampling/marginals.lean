import Proofs
open HaleIR.Sampling HaleIR.Sampling.Marginal

def coin : Population Nat := ⟨[0,1], by decide⟩
def states : Population Nat := ⟨[0,1,2,3], by decide⟩
def extra : Population Nat := ⟨[0,1,2,3,4,5,6,7], by decide⟩
def good (i : Nat) := [i % 2, i / 2]
def repeated (i : Nat) := [i % 2, i % 2]

#guard decide (Histogram coin 2 states good 1)
#guard decide (Histogram coin 2 extra (fun i => good (i % 4)) 2)
-- A stream that always repeats one bit is fair in each position but
-- cannot provide the product distribution of two bits.
#guard !decide (Histogram coin 2 states repeated 1)
#guard !decide (Histogram coin 2 states good 2)
#guard !decide (Histogram coin 2 states (fun i => [i]) 1)

-- Observing black succeeds. Missing output fails at any tolerance.
#guard accepts (some 0) 0 0
#guard !accepts none 0 99999
#guard !accepts (some 4) 6 1
#guard accepts (some 4) 6 2

-- Read two complete invocations of the projected camera. The values
-- are recovered from the lines observed by an accepting host.
def observed := Recording.picture sweep_0_0 2 (fun _ _ => List.replicate 8 0)
  Recording.accept (fun _ => ()) ()
#guard observed [0,0] == some 16
#guard observed [4,2] == some 224
#guard observed [4,5] == some 96
#guard observed [8,8] == none
