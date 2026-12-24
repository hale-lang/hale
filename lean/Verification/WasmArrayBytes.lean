/- Relate the machine's truncated addresses to byte positions in the
   module's initial linear memory. The placement premise concerns whole
   spans. No padding, alignment or distinct input buffers are assumed. -/
namespace HaleWasm
open HaleTrace HaleTrace.Arrays HaleIR.Buffer HaleIR.Buffer.LittleEndian

variable {s : Shape} {v : View} {code : Trace.ArrayEntry}

def WasmFits (s : Shape) (v : View) (code : Trace.ArrayEntry) : Prop :=
  ∀ p n, s.widths[p]? = some (some n) → (v.base p).toNat + 8*n ≤ code.bytes

theorem WasmFits.declared (fits : WasmFits s v code) (a : HaleTrace.W)
    (inside : Declared s.widths v a) : a.toNat < code.bytes := by
  obtain ⟨p,n,decl,lt⟩ := inside
  have limit := fits _ _ decl
  have add := BitVec.toNat_add (a - v.base p) (v.base p)
  rw [BitVec.sub_add_cancel] at add
  rw [add]
  exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) (by omega)

theorem WasmFits.source (fits : WasmFits s v code) (small : code.bytes ≤ 2^32) :
    Fits s v := by
  intro p n decl
  exact Nat.le_trans (fits _ _ decl) (by omega)

-- A final-memory equality alone would allow writing a read-only byte
-- and restoring it. Bound the actual i32 destinations on every path,
-- even with arbitrary results at earlier loads and runtime calls.
private def offset (reg : Nat) : Term → Option Nat
  | .arg i => if i == reg then some 0 else none
  | .add (.arg i) (.lit k) => if i == reg then some k else none
  | _ => none

private theorem offset_eval {reg k : Nat} {a : Term} (h : offset reg a = some k)
    (e : Env) (w : Nat → Nat) :
    a.eval 128 w e = e.reg reg + BitVec.ofNat 64 k := by
  unfold offset at h
  split at h <;> simp_all [Term.eval] <;> grind

def storeBounds (reg bytes : Nat) : Tree → Bool
  | .branch _ y n => storeBounds reg bytes y && storeBounds reg bytes n
  | .step (.store a n _) t =>
    (offset reg a).any (fun k => decide (0 < n ∧ k+n ≤ bytes)) && storeBounds reg bytes t
  | .step _ t => storeBounds reg bytes t
  | _ => true

private theorem store_span {reg bytes : Nat} {e : Env}
    (fits : (e.reg reg).toNat + bytes ≤ 2^32) {t : Tree}
    (ok : storeBounds reg bytes t = true)
    (site : Nat) (w : Nat → Nat) {addr : HaleTrace.W} {n : Nat} {x : HaleTrace.W}
    (did : Did.store addr n x ∈ ((truncate t).run 128 e site w).1) :
    (e.reg reg).toNat ≤ addr.toNat ∧ addr.toNat + n ≤ (e.reg reg).toNat + bytes := by
  induction t generalizing site w with
  | halt | ret | stuck => simp [truncate,Tree.run] at did
  | branch c y z iy iz =>
    simp only [storeBounds,Bool.and_eq_true] at ok
    simp only [truncate,Tree.run] at did
    split at did
    · exact iy ok.1 site w did
    · exact iz ok.2 site w did
  | step ev t ih =>
    cases ev with
    | load | call =>
      simp only [truncate,Tree.run,Event.did,List.mem_cons,reduceCtorEq,false_or] at did
      exact ih ok _ _ did
    | store a len val =>
      simp only [storeBounds,Bool.and_eq_true] at ok
      simp only [truncate,Tree.run,List.mem_cons] at did
      rcases did with eq | later
      · cases h : offset reg a with
        | none => simp [h] at ok
        | some k =>
          simp [h] at ok
          simp only [Event.did,Did.store.injEq] at eq
          rw [eq.1,eq.2.1]
          have off : (BitVec.ofNat 64 k).toNat = k := Nat.mod_eq_of_lt (by omega)
          have add := BitVec.toNat_add_of_lt (x := e.reg reg) (y := BitVec.ofNat 64 k) (by omega)
          simp only [Term.eval,offset_eval h,BitVec.toNat_and,add,off,BitVec.toNat_ofNat]
          rw [show (2^32-1) % 2^64 = 2^32-1 by decide,Nat.and_two_pow_sub_one_eq_mod,
            Nat.mod_eq_of_lt (by omega)]
          omega
      · exact ih ok.2 _ _ later

def OutputOnly (code : Trace.ArrayEntry) (regs : List Nat) (p : Scatter.Program s) : Prop :=
  ∀ (e : Env) v, Placed regs v e.reg → WasmFits s v code →
    ∀ width, s.widths[p.port]? = some (some width) →
    ∀ a n x, Did.store a n x ∈ (code.machine.run 128 e 0 (fun _ => 8)).1 →
      (v.base p.port).toNat ≤ a.toNat ∧ a.toNat + n ≤ (v.base p.port).toNat + 8*width

theorem outputOnly {regs : List Nat} {p : Scatter.Program s} (small : code.bytes ≤ 2^32)
    (ok : storeBounds (port regs p.port) (8 * s.widths[p.port]?.join.getD 0) code.tree = true) :
    OutputOnly code regs p := by
  intro e v placed fits width decl a n x did
  have fit := Nat.le_trans (fits _ _ decl) small
  rw [placed.base] at fit ⊢
  simp only [decl,Option.join_some,Option.getD_some] at ok
  exact store_span fit ok _ _ did

def linear (m : HaleTrace.Arrays.Heap) (q : Nat) := m (BitVec.ofNat 64 q)

-- Agreement on Declared transfers to every byte of a nonwrapping port.
private theorem port_byte {last : HaleTrace.Arrays.Heap} {after : HaleMemory.Bytes}
    (agree : Agree (Declared s.widths v) last (memory after)) (fits : Fits s v)
    {p n q : Nat} (decl : s.widths[p]? = some (some n))
    (lo : (v.base p).toNat ≤ q) (hi : q < (v.base p).toNat + 8*n) :
    linear last q = after q := by
  have limit := fits _ _ decl
  let x := BitVec.ofNat 64 q
  have repr : x.toNat = q := Nat.mod_eq_of_lt (by omega)
  have offset := BitVec.toNat_sub_of_le (x := x) (y := v.base p) (by change (v.base p).toNat ≤ x.toNat; omega)
  have same := agree x ⟨p,n,decl,by omega⟩
  exact same.trans (congrArg after repr)

-- The postcondition uses the bytes actually left in linear memory.
-- A component with no comparison has no inferred error bound.
def Words (code : Trace.ArrayEntry) (regs : List Nat) (p : Scatter.Program s)
    (expanded : HaleIR.Expr s.reads.length .word) : Prop :=
  ∀ (e : Env) v m, Placed regs v e.reg → WasmFits s v code →
    code.machine.Meets (Declared s.widths v) code.quiet 128
      (fun x last =>
        x = HaleIR.eval (HaleIR.Buffer.inputs s (view v) (memory m)) expanded ∧
        (∀ i n, s.widths[i]? = some (some n) → ∀ q,
          (v.base i).toNat ≤ q → q < (v.base i).toNat + 8*n →
          (∀ a ∈ p.stores, ¬ (HaleMemory.Span.mk (destination a v) 8).contains q) →
          linear last q = m q) ∧
        ∀ reports complete, Scatter.Transfer p expanded reports complete →
        ∀ r ∈ reports,
          let atByte := destination r.field v
          let reference : HaleTrace.W := HaleIR.eval (HaleIR.Buffer.inputs s (view v) (memory m)) r.reference
          let actual := BitVec.ofNat 64 (HaleMemory.readLE (linear last) atByte 8)
          atByte + 8 ≤ code.bytes ∧
          r.lo ≤ reference.toInt - actual.toInt ∧ reference.toInt - actual.toInt ≤ r.hi)
      e 0 (fun _ => 8) (memory m)

theorem ArrayCarries.words {r : Source.Routine s} {regs : List Nat}
    {p : Scatter.Program s} {expanded : HaleIR.Expr s.reads.length .word}
    (run : ArrayCarries r regs code) (small : code.bytes ≤ 2^32)
    (execution : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update)
    (projected : Scatter.Projected p expanded) : Words code regs p expanded := by
  intro e v m placed fits
  have src := fits.source small
  obtain ⟨y,after,got,ok⟩ := run e v (memory m) placed fits.declared
  rw [execution.bytes v m src] at got
  cases got
  refine Tree.Meets.mono ?_ ok
  rintro x last ⟨ret,same⟩
  refine ⟨ret,fun i n decl q lo hi free =>
    (port_byte same src decl lo hi).trans (projected.frame v m q free),?_⟩
  intro reports complete transfer r hr
  have hit := List.get_mem p.stores r.slot
  obtain ⟨decl,_,lt,_⟩ := (transfer.source.stores r.field hit).bounds
  have bound := fits _ _ decl
  have read : HaleMemory.readLE (linear last) (destination r.field v) 8 =
      HaleMemory.readLE (p.update v m) (destination r.field v) 8 := by
    apply LittleEndian.agree
    intro i hi
    apply port_byte same src decl <;> unfold destination <;> omega
  dsimp only
  rw [read]
  have out := transfer.outcome r hr v m src
  exact ⟨by unfold destination; omega,out.1,out.2.1⟩

end HaleWasm
