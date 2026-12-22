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

set_option maxRecDepth 8192

-- CMP records its operands. The record survives MOV in either order,
-- so both schedules of the same maximum decode to one value and one
-- trace length. An arithmetic write drops the record, and CMOV
-- without a recorded comparison is refused.
example : ∀ x y : W, run ((haleSysV 2 [0x48,0x39,0xd6,0x48,0x89,0xd0,0x48,0x0f,0x4f,0xc6,0xc3]).map
    Entry.value) [x,y] = some (if x.toInt > y.toInt then x else y) := by
  intro x y
  conv => lhs; arg 1; cbv
  conv => lhs; simp only [run, Expr.eval, Cmp.select, Option.bind_eq_bind, Option.pure_def,
    Option.bind_some, List.getD, List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some]
  all_goals
    apply congrArg some
    (repeat' split) <;> first | rfl | (apply BitVec.eq_of_toInt_eq; omega) | grind
example : ∀ x y : W, run ((haleSysV 2 [0x48,0x89,0xd0,0x48,0x39,0xd6,0x48,0x0f,0x4f,0xc6,0xc3]).map
    Entry.value) [x,y] = some (if x.toInt > y.toInt then x else y) := by
  intro x y
  conv => lhs; arg 1; cbv
  conv => lhs; simp only [run, Expr.eval, Cmp.select, Option.bind_eq_bind, Option.pure_def,
    Option.bind_some, List.getD, List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some]
  all_goals
    apply congrArg some
    (repeat' split) <;> first | rfl | (apply BitVec.eq_of_toInt_eq; omega) | grind
example : (haleSysV 2 [0x48,0x39,0xd6,0x48,0x89,0xd0,0x48,0x0f,0x4f,0xc6,0xc3]).map Entry.trace =
    (haleSysV 2 [0x48,0x89,0xd0,0x48,0x39,0xd6,0x48,0x0f,0x4f,0xc6,0xc3]).map Entry.trace := by
  decide +kernel
example : haleSysV 2 [0x48,0x89,0xd0,0x48,0x39,0xd6,0x48,0x01,0xf0,0x48,0x0f,0x4f,0xc6,0xc3] =
    none := by decide +kernel
example : haleSysV 2 [0x48,0x89,0xd0,0x48,0x0f,0x4f,0xc6,0xc3] = none := by decide +kernel

-- Non-SIB LEA uses a signed displacement and preserves the comparison.
example : run ((haleSysV 1 [0x48,0x8d,0x46,0xff,0xc3]).map Entry.value) [0] =
    some 0xffffffffffffffff := by decide +kernel
example : run ((haleSysV 4 [0x49,0x8d,0x80,0,0xff,0xff,0xff,0xc3]).map Entry.value)
    [0,0,0,259] = some 3 := by decide +kernel
example : haleSysV 1 [0x48,0x8d,0x46] = none := by decide +kernel
example : haleSysV 1 [0x48,0x8d,0x86,0,0,0] = none := by decide +kernel
example : haleSysV 1 [0x48,0x8d,0x47,1,0xc3] = none := by decide +kernel
example : haleSysV 1 [0x48,0x8d,0x5e,1,0x31,0xc0,0xc3] = none := by decide +kernel
example : haleSysV 1 [0x48,0x8d,0xc6,1,0xc3] = none := by decide +kernel
