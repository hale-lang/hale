import Artifact

open HaleWord
set_option maxHeartbeats 6000000

-- Both decoders are tested on every native host. Only ABI inputs are
-- defined at entry. Out-of-arity reads, writes to preserved registers
-- and memory forms of an otherwise supported instruction are refused.
example : haleSysV 1 [0x48,0x89,0xd0,0xc3] = none := by decide +kernel
example : haleARM 2 [64,12,1,155,192,3,95,214] = none := by decide +kernel
example : haleSysV 3 [0x48,0x0f,0xaf,0x3e,0xc3] = none := by decide +kernel
example : haleSysV 3 [0x48,0x89,0xfb,0x48,0x89,0xf8,0xc3] = none := by decide +kernel
example : haleARM 1 [19,0,0,139,192,3,95,214] = none := by decide +kernel
example : haleSysV 6 [0x31,0xc0,0xc3] = none := by decide +kernel
example : haleARM 8 [192,3,95,214] = none := by decide +kernel

-- Returning the arena, interpreting an old-style argument-zero
-- identity, or entering a callback without live TLS fails closed.
example : haleARM 1 [192,3,95,214] = none := by decide +kernel
example : haleSysV 1 [0x48,0x89,0xf8,0xc3] = none := by decide +kernel
example : invoke .callback 1 (some (.input 0)) ⟨1,0,1⟩ [5] = none := by decide +kernel
example : invoke .hale64 1 (some (.input 0)) ⟨3,0,0⟩ [3,7] = some 7 := by decide +kernel
example : invoke .hale32 1 (some (.input 0)) ⟨3,0,0⟩ [7] = none := by decide +kernel
example : invoke .wasm 1 (some (.input 0)) ⟨3,1,0⟩ [5] = none := by decide +kernel

-- Last register arguments, a nullary return and positional products.
example : ∀ a b : W, run ((haleSysV 5 [0x4b,0x8d,4,8,0xc3]).map Entry.value)
    [0,0,0,a,b] = some (a+b) := by
  intro a b
  conv => lhs; arg 1; cbv
  simp [run, Expr.eval, List.getD]
example : ∀ a : W, run ((haleARM 7 [224,3,7,170,192,3,95,214]).map Entry.value)
    [0,0,0,0,0,0,a] = some a := by
  intro a
  conv => lhs; arg 1; cbv
  simp [run, Expr.eval, List.getD]
example : run ((haleARM 0 [160,4,128,82,192,3,95,214]).map Entry.value) [] =
    some 37 := by decide +kernel
example : haleARM 0 [160,4,192,82,192,3,95,214] = none := by decide +kernel
example : run ((haleSysV 0 [0xb8,1,0,0,0x80,0xc3]).map Entry.value) [] =
    some 0x80000001 := by decide +kernel
example : ∀ x y z : W, run ((haleARM 3 [64,12,1,155,192,3,95,214]).map Entry.value) [x,y,z] = some (x*y+z) := by
  intro x y z
  conv => lhs; arg 1; cbv
  simp [run, Expr.eval, List.getD] <;> grind
example : ∀ x y z : W, run ((haleSysV 3 [0x48,0x0f,0xaf,0xf2,0x48,0x8d,4,0x0e,0xc3]).map Entry.value) [x,y,z] = some (x*y+z) := by
  intro x y z
  conv => lhs; arg 1; cbv
  simp [run, Expr.eval, List.getD] <;> grind
