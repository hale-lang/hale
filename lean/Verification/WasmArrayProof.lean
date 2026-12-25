namespace HaleWasm
open HaleTrace HaleTrace.Arrays HaleIR.Buffer HaleIR.Buffer.Source HaleIR.Buffer.LittleEndian

-- Truncate the lifted address, on each load and store, to its actual
-- Wasm32 value. The arrays checker reasons about the lifted tree.
private def truncate : Tree → Tree
  | .step (.load a n) t => .step (.load (Term.band a (.lit (2^32 - 1))) n) (truncate t)
  | .step (.store a n x) t => .step (.store (Term.band a (.lit (2^32 - 1))) n x) (truncate t)
  | .step (.call f args frame) t => .step (.call f args frame) (truncate t)
  | .branch c y n => .branch c (truncate y) (truncate n)
  | t => t

private theorem fits_low {A : HaleTrace.W → Prop} {limit : Nat} (fits : ∀ a, A a → a.toNat < limit)
    (small : limit ≤ 2^32) (a : Term) (sp : Nat) (w : Nat → Nat) (e : Env) (n : Nat)
    (ok : Covers A (a.eval sp w e) n) (pos : 0 < n) :
    (Term.band a (.lit (2^32 - 1))).eval sp w e = a.eval sp w e := by
  have ha : A (a.eval sp w e) := by simpa using ok 0 pos
  have bound := Nat.lt_of_lt_of_le (fits _ ha) small
  apply BitVec.eq_of_toNat_eq
  simp only [Term.eval,BitVec.toNat_and,BitVec.toNat_ofNat]
  rw [show (2^32 - 1) % 2^64 = 2^32 - 1 by decide, Nat.and_two_pow_sub_one_eq_mod,
      Nat.mod_eq_of_lt bound]

private theorem truncate_meets {A : HaleTrace.W → Prop} {limit : Nat}
    (fits : ∀ a, A a → a.toNat < limit) (small : limit ≤ 2^32)
    (quiet : List Int) (sp : Nat) (post : HaleTrace.W → HaleTrace.Arrays.Heap → Prop) (t : Tree)
    (e : Env) (site : Nat) (w : Nat → Nat) (m : HaleTrace.Arrays.Heap) (h : t.Meets A quiet sp post e site w m) :
    (truncate t).Meets A quiet sp post e site w m := by
  induction t generalizing e site w m with
  | halt | stuck | ret => exact h
  | branch c y n ihy ihn =>
    simp only [truncate,Tree.Meets] at h ⊢
    split at h <;> rename_i hc <;> simp only [hc,ite_true,ite_false,Bool.false_eq_true]
    · exact ihy _ _ _ _ h
    · exact ihn _ _ _ _ h
  | step ev t ih =>
    cases ev with
    | call f args frame =>
      simp only [truncate,Tree.Meets] at h ⊢
      exact ⟨h.1,fun x m' eq => ih _ _ _ _ (h.2 x m' eq)⟩
    | load a n =>
      simp only [truncate,Tree.Meets] at h ⊢
      cases n with
      | zero => simp only [HaleTrace.Arrays.Heap.load,HaleMemory.readLE] at h ⊢; exact ⟨fun _ lt => by omega, ih _ _ _ _ h.2⟩
      | succ k =>
        rw [fits_low fits small a sp w e _ h.1 (by omega)]
        exact ⟨h.1,ih _ _ _ _ h.2⟩
    | store a n x =>
      simp only [truncate,Tree.Meets] at h ⊢
      cases n with
      | zero => simp at h ⊢; exact ⟨fun _ lt => by omega, ih _ _ _ _ h.2⟩
      | succ k =>
        rw [fits_low fits small a sp w e _ h.1 (by omega)]
        exact ⟨h.1,ih _ _ _ _ h.2⟩

/-- The executable tree contains the actual Wasm32 effective addresses. -/
def Trace.ArrayEntry.machine (code : Trace.ArrayEntry) := truncate code.tree

def ArrayCarries {s : Shape} (r : Routine s) (regs : List Nat) (code : Trace.ArrayEntry) : Prop :=
  ∀ (e : Env) (v : View) (m : HaleTrace.Arrays.Heap), Placed regs v e.reg →
    (∀ a, Declared s.widths v a → a.toNat < code.bytes) →
    ∃ y after, r.run (view v) (codec v) m = some (y, after) ∧
      code.machine.Meets (Declared s.widths v) code.quiet 128
        (fun x last => x = y ∧ Agree (Declared s.widths v) last after) e 0 (fun _ => 8) m

theorem array_carries {s : Shape} {r : Routine s} {regs : List Nat} {code : Trace.ArrayEntry}
    (small : code.bytes ≤ 2^32)
    (run : Carries code.quiet 128 regs r code.tree) : ArrayCarries r regs code := by
  intro e v m placed fits
  obtain ⟨y,after,got,ok⟩ := run e v m placed
  exact ⟨y,after,got,truncate_meets fits small _ _ _ _ _ _ _ _ ok⟩

end HaleWasm
