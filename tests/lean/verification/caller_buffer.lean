-- Concrete controls for the generated measurements.hl projection.
import Proofs
open HaleIR.Equations0 HaleIR.Structural.Output

private def initial : HaleMemory.Bytes := fun p => BitVec.ofNat 8 p
private def offer (x : D1) (start size off room : Nat) :=
  publish stream x initial 32 ⟨start, size⟩ off room

private def short : D1 := .c1 65 (.c1 255 .c2)

-- Two bytes and the error terminal survive. Check both padding bytes,
-- the unused tail of the advertised window and the next allocation.
example : (match offer short 10 6 2 3 with
  | some (m, 2, .c2) => [m 10, m 11, m 12, m 13, m 14, m 15, m 16]
  | _ => []) = [10, 11, 65, 255, 14, 15, 16] := by decide +kernel

-- The last byte need not leave room for a one-past pointer.
example : (match offer short (2^32 - 2) 2 0 2 with
  | some (m, 2, .c2) => [m (2^32 - 2), m (2^32 - 1), m 0]
  | _ => []) = [65, 255, 0] := by decide +kernel
example : (match offer .c0 10 0 0 0 with
  | some (m, 0, .c0) => m 10
  | _ => 0) = 10 := by decide +kernel

-- Truncating the result, accepting a short region because the actual
-- prefix fits, wrapping the allocation or narrowing a word all fail.
example : (offer short 10 2 0 1).isNone := by decide +kernel
example : (offer short 10 4 2 3).isNone := by decide +kernel
example : (offer short (2^32 - 2) 3 0 2).isNone := by decide +kernel
example : (offer short 1 (2^32 - 1) (2^32 - 2) 2).isNone := by decide +kernel
example : (offer .c0 (2^32 - 1) 1 1 0).isNone := by decide +kernel
example : (offer .c0 0 (2^32) 0 (2^32)).isNone := by decide +kernel
example : (offer (.c1 10 (.c1 256 .c0)) 10 2 0 2).isNone := by decide +kernel
example : (offer (.c1 (-1) .c0) 10 2 0 2).isNone := by decide +kernel
