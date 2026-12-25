/- The shared store checker reasons about lifted terms. Run its write
   confinement proof on the same masked addresses as ArrayCarries. -/
namespace HaleWasm
open HaleTrace HaleTrace.Arrays HaleTrace.Quantized HaleIR.Buffer HaleIR.Buffer.Source
open HaleIR.Buffer.LittleEndian

def WasmFits (s : Shape) (v : View) (code : Trace.ArrayEntry) : Prop :=
  ∀ a, Declared s.widths v a → a.toNat < code.bytes

private theorem truncate_rw {R Wset : HaleTrace.W → Prop} {limit : Nat}
    (fits : ∀ a, R a → a.toNat < limit) (small : limit ≤ 2^32)
    (sub : ∀ {a}, Wset a → R a) {quiet : List Int} {sp : Nat} {t : Tree}
    {e : Env} {site : Nat} {w : Nat → Nat} {m : HaleTrace.Arrays.Heap}
    (ok : MeetsRW R Wset quiet sp (fun _ _ => True) t e site w m) :
    MeetsRW R Wset quiet sp (fun _ _ => True) (truncate t) e site w m := by
  induction t generalizing e site w m with
  | halt | stuck | ret => exact ok
  | branch c y n iy iz =>
    simp only [truncate,MeetsRW] at ok ⊢
    split at ok <;> rename_i h <;> simp only [h,ite_true,ite_false,Bool.false_eq_true]
    · exact iy ok
    · exact iz ok
  | step ev t ih =>
    cases ev with
    | call f args frame =>
      exact ⟨ok.1, fun x m' eq => ih (ok.2 x m' eq)⟩
    | load a n =>
      simp only [truncate,MeetsRW] at ok ⊢
      cases n with
      | zero =>
        simp only [HaleTrace.Arrays.Heap.load,HaleMemory.readLE] at ok ⊢
        exact ⟨fun _ lt => by omega,ih ok.2⟩
      | succ k =>
        rw [fits_low fits small a sp w e _ ok.1 (by omega)]
        exact ⟨ok.1,ih ok.2⟩
    | store a n x =>
      simp only [truncate,MeetsRW] at ok ⊢
      cases n with
      | zero =>
        simp at ok ⊢
        exact ⟨fun _ lt => by omega,ih ok.2⟩
      | succ k =>
        rw [fits_low (A := Wset) (fun b hb => fits b (sub hb)) small a sp w e _ ok.1 (by omega)]
        exact ⟨ok.1,ih ok.2⟩

def linkedRun {s : Shape} {r : Routine s} {regs : List Nat}
    {code : Trace.ArrayEntry} {outPort : Nat}
    (run : ArrayCarries r regs code) (small : code.bytes ≤ 2^32)
    (only : storesOnly code.quiet regs outPort r code.tree = true) :
    LinkedRun s outPort r where
  Ctx := Env
  Ready e v := Placed regs v e.reg ∧ WasmFits s v code
  Exec e R Wset m post := MeetsRW R Wset code.quiet 128 post code.machine e 0 (fun _ => 8) m
  mono h ok := ok.mono h
  frame sub ok := ok.frame sub
  congr same ok := ok.congr same
  run e v m ready := by
    obtain ⟨placed,fits⟩ := ready
    obtain ⟨y,after,source,ok⟩ := run e v m placed fits
    have rw := storesOnly_meetsRW only 128 e v m placed
    have masked := truncate_rw fits small onlyPort_declared rw
    exact ⟨y,after,source,(meets_and_meetsRW ok masked).mono (fun _ _ h => h.1)⟩

end HaleWasm
